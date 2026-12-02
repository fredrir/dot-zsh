//! Aliases as startup code sets them, in source order and deferred code's
//! included, and their expansion in the statements zsh parses with them.

use std::collections::BTreeSet;
use std::ops::Range;

use zshrs_parse::parser::{ZshCommand, ZshList};

use super::edits::Edits;
use super::ledger::{ANY, Key, Touch};
use super::walk::{self, Visit};
use super::{Compiler, Cx, EVAL_FRAMES, Origin, RAISE, STOPPED};
use crate::alias::{self, Kind, Left};
use crate::expand;
use crate::scan;
use crate::script::{self, Script};
use crate::wordcode::{self, Expansion};

const PATH_DEPENDENT: &[&str] = &[
    "not known on every path",
    "aliases option not known on every path",
    "names a function",
];

const MARKER: &str = "__dzv_alias";

const TABLES: &[&str] = &[
    "aliases",
    "galiases",
    "saliases",
    "dis_aliases",
    "dis_galiases",
    "dis_saliases",
];

impl Compiler {
    pub(super) fn alias_command(&mut self, command: &str, args: &[String]) {
        let mut flags = String::new();
        let mut operands = Vec::new();
        let mut ended = false;
        for arg in args {
            match arg.as_str() {
                "--" if !ended => ended = true,
                flag if !ended && flag.len() > 1 && flag.starts_with(['-', '+']) => {
                    flags.push_str(&flag[1..]);
                }
                _ => {
                    ended = true;
                    operands.push(arg);
                }
            }
        }
        let suffix = flags.contains('s');
        let values: Vec<Option<String>> = operands
            .iter()
            .map(|operand| expand::scalar(operand, &self.state))
            .collect();
        let table = &mut self.state.alias_table;
        match command {
            "alias" if !flags.contains('L') => {
                let kind = match (suffix, flags.contains('g')) {
                    (true, _) => Kind::Suffix,
                    (false, true) => Kind::Global,
                    (false, false) => Kind::Regular,
                };
                for (operand, value) in operands.iter().zip(values) {
                    match value {
                        Some(value) => {
                            if let Some((name, text)) = value.split_once('=') {
                                table.define(kind, name, Some(text.to_string()));
                            }
                        }
                        None => match literal_name(operand) {
                            Some(name) => table.define(kind, name, None),
                            None => table.forget_all(),
                        },
                    }
                }
            }
            "unalias" if flags.contains('a') => table.remove_where(suffix, |_| true),
            "unalias" => {
                for value in values {
                    match (value, flags.contains('m')) {
                        (Some(pattern), true) => match glob::Pattern::new(&pattern) {
                            Ok(pattern) => table.remove_where(suffix, |name| pattern.matches(name)),
                            Err(_) => table.forget_all(),
                        },
                        (Some(name), false) => table.remove(suffix, &name),
                        (None, _) => table.forget_all(),
                    }
                }
            }
            "disable" | "enable" if flags.contains('a') => {
                for value in values {
                    match value {
                        Some(name) => table.forget(&name),
                        None => table.forget_all(),
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn record_alias_body(&mut self, names: &[String], body: &[ZshList]) {
        let commands = alias_commands(body);
        for name in names {
            match commands.is_empty() {
                true => self.alias_bodies.remove(name),
                false => self.alias_bodies.insert(name.clone(), commands.clone()),
            };
        }
    }

    pub(super) fn alias_call(&mut self, name: &str, args: &[String]) -> bool {
        if name == "_omz_source" && self.helper_ok("_omz_source") && !self.state.omz_alias_styles {
            return true;
        }
        let Some(commands) = self.alias_bodies.get(name).cloned() else {
            return false;
        };
        let values: Vec<Option<String>> = args
            .iter()
            .map(|arg| expand::scalar(arg, &self.state))
            .collect();
        self.alias_effects(&commands, |raw, state| {
            positional(raw, &values).or_else(|| expand::scalar(raw, state))
        })
    }

    pub(super) fn alias_unfollowed(&mut self, lists: &[ZshList]) {
        let commands = alias_commands(lists);
        if !commands.is_empty()
            && !self.alias_effects(&commands, |raw, state| expand::scalar(raw, state))
        {
            self.state.alias_table.forget_all();
        }
    }

    fn alias_effects(
        &mut self,
        commands: &[Vec<String>],
        resolve: impl Fn(&str, &crate::state::State) -> Option<String>,
    ) -> bool {
        let mut names = Vec::new();
        for words in commands {
            let Some((command, operands)) = words.split_first() else {
                continue;
            };
            let mut flags = String::new();
            let mut ended = false;
            for operand in operands {
                if !ended && operand.len() > 1 && operand.starts_with(['-', '+']) {
                    ended |= operand == "--";
                    flags.push_str(&operand[1..]);
                    continue;
                }
                ended = true;
                let raw = match command.as_str() {
                    _ if flags.contains('L') => continue,
                    "alias" => match unquoted_split(operand) {
                        Some(raw) => raw,
                        None => continue,
                    },
                    _ if flags.contains(['a', 'm']) => return false,
                    _ => operand.as_str(),
                };
                let kind = match (command.as_str(), flags.contains('s'), flags.contains('g')) {
                    ("unalias", suffix, _) => Err(suffix),
                    (_, true, _) => Ok(Kind::Suffix),
                    (_, false, true) => Ok(Kind::Global),
                    _ => Ok(Kind::Regular),
                };
                match resolve(raw, &self.state) {
                    Some(alias) => names.push((alias, kind)),
                    None => return false,
                }
            }
        }
        for (alias, kind) in names {
            let table = &mut self.state.alias_table;
            match kind {
                Ok(kind) => table.define(kind, &alias, None),
                Err(suffix) => table.maybe_remove(suffix, &alias),
            }
        }
        true
    }

    pub(super) fn alias_option(&mut self, command: &str, args: &[String]) {
        let values: Vec<Option<String>> = args
            .iter()
            .map(|arg| expand::scalar(arg, &self.state))
            .collect();
        let option = &mut self.state.alias_table.option;
        match command {
            "setopt" | "unsetopt" => {
                for value in &values {
                    let Some(value) = value else {
                        *option = None;
                        continue;
                    };
                    if value.starts_with(['-', '+']) {
                        continue;
                    }
                    let name: String = value
                        .chars()
                        .filter(|c| *c != '_')
                        .flat_map(char::to_lowercase)
                        .collect();
                    let set = match name.as_str() {
                        "aliases" => true,
                        "noaliases" => false,
                        _ => continue,
                    };
                    *option = Some(set == (command == "setopt"));
                }
            }
            "emulate" => {
                let words: Vec<&str> = values.iter().flatten().map(String::as_str).collect();
                if words.len() != values.len() || words.contains(&"-c") {
                    return;
                }
                if words.iter().any(|word| !word.starts_with(['-', '+'])) {
                    *option = Some(true);
                }
                let mut rest = words.iter();
                while let Some(word) = rest.next() {
                    if matches!(*word, "-o" | "+o") {
                        let name = rest.next().map(|name| name.replace('_', "").to_lowercase());
                        match name.as_deref() {
                            Some("aliases") => *option = Some(*word == "-o"),
                            Some("noaliases") => *option = Some(*word == "+o"),
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn alias_touches(&mut self, touches: &[(Touch, Key)]) {
        for (touch, (kind, name)) in touches {
            if *touch == Touch::Call {
                continue;
            }
            let table = &mut self.state.alias_table;
            match *kind {
                "alias" if self.alias_call_handled => {}
                "alias" if name == ANY => table.forget_all(),
                "alias" => table.forget(name),
                "option" if name == ANY || name == "aliases" => table.option = None,
                "var" if TABLES.contains(&name.as_str()) => table.forget_all(),
                "var" if name == "options" => table.option = None,
                _ => {}
            }
        }
    }

    pub(super) fn join_alias_exits(&mut self) {
        for table in self.alias_exits.pop().unwrap_or_default() {
            self.state.alias_table.merge(&table);
        }
    }

    pub(super) fn alias_segment(
        &mut self,
        script: &Script,
        range: Range<usize>,
        mark: (usize, usize, usize),
        event: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        if cx.analysis || self.dead > 0 {
            return;
        }
        let handled = edits.handled_since(script, mark);
        edits.alias_done.push(range.clone());
        if handled
            .iter()
            .any(|done| done.start <= range.start && range.end <= done.end)
        {
            return;
        }
        let nested: Vec<alias::Edit> = edits
            .aliases
            .iter()
            .filter(|edit| range.start <= edit.range.start && edit.range.end <= range.end)
            .map(|edit| edit.shifted_back(range.start))
            .collect();
        let text = &script.text[range.clone()];
        let outside = |edit: &alias::Edit| {
            let edit = edit.range.start + range.start..edit.range.end + range.start;
            !handled
                .iter()
                .any(|done| done.start < edit.end && edit.start < done.end)
        };
        let replaced = edits.replaced_since(mark);
        match self.alias_rewrite(text, &nested, outside) {
            Ok(found) => edits
                .aliases
                .extend(found.iter().map(|edit| edit.shifted(range.start))),
            Err(left) if event && !replaced && self.runtime_parse_fits(text, &left) => {
                self.runtime_parse(text, range, edits);
            }
            Err(left) => {
                let line = script.text[..range.start].matches('\n').count() + 1;
                self.alias_left(cx, line, left);
            }
        }
    }

    fn runtime_parse_fits(&self, text: &str, left: &Left) -> bool {
        if !PATH_DEPENDENT.contains(&left.reason) || self.defer_suspended > 0 || self.loops > 0 {
            return false;
        }
        let (Ok(program), Some(_)) = (script::parse(text), alias::words(text)) else {
            return false;
        };
        let scan = scan::scan(text);
        if scan.unterminated || !scan.zero_refs.is_empty() || !scan.unsupported_zero.is_empty() {
            return false;
        }
        if walk::file_returns(&program.lists) != Some(0) {
            return false;
        }
        let definition = matches!(program.lists.as_slice(), [list]
            if matches!(walk::sole(list), Some(ZshCommand::FuncDef(node)) if node.auto_call_args.is_none()));
        definition || !EVAL_FRAMES.iter().any(|name| text.contains(name))
    }

    fn runtime_parse(&mut self, text: &str, range: Range<usize>, edits: &mut Edits) {
        let words: BTreeSet<String> = alias::words(text)
            .unwrap_or_default()
            .into_iter()
            .filter(|word| word.plain)
            .map(|word| text[word.range].to_string())
            .collect();
        for word in words {
            self.touch(Touch::Call, ("alias", word));
        }
        let statement = format!(
            "{{ {}\n}} always {{ {STOPPED} }}",
            text.trim_end_matches('\n')
        );
        let quoted = statement.replace('\'', r"'\''");
        self.use_helper(RAISE);
        edits.replace_bytes(
            range,
            format!("\\builtin eval '{quoted}'\n_dot_zsh_raise\n"),
        );
    }

    pub(super) fn alias_piece(&mut self, text: String, cx: &Cx) -> String {
        if cx.analysis || self.dead > 0 {
            return text;
        }
        match self.alias_rewrite(&text, &[], |_| true) {
            Ok(found) => alias::apply(&text, &found, true),
            Err(left) => {
                let line = self.line;
                self.alias_left(cx, line, left);
                text
            }
        }
    }

    pub(super) fn alias_rewrite(
        &mut self,
        text: &str,
        nested: &[alias::Edit],
        keep: impl Fn(&alias::Edit) -> bool,
    ) -> Result<Vec<alias::Edit>, Left> {
        let words = alias::words(text);
        let mentioned = match &words {
            Some(words) => alias::mentioned(text, words, &self.alias_parse, &self.alias_seen),
            None => alias::mentioned_anywhere(text, &self.alias_parse, &self.alias_seen),
        };
        if !mentioned && nested.is_empty() {
            return Ok(Vec::new());
        }
        let Some(zsh) = self.zsh.clone() else {
            return Err(Left {
                name: String::new(),
                reason: "zsh not found",
            });
        };
        let found: Vec<alias::Edit> = match &words {
            Some(words) => alias::plan(text, words, &self.alias_parse, &self.alias_seen)?
                .into_iter()
                .filter(|edit| keep(edit))
                .collect(),
            None => Vec::new(),
        };
        let mut all: Vec<alias::Edit> = nested
            .iter()
            .cloned()
            .chain(found.iter().cloned())
            .collect();
        all.sort_by_key(|edit| edit.range.start);
        let expanded = alias::apply(text, &all, false);
        let protected = alias::apply(text, &all, true);
        let reparses = protected == text
            || script::parse(&protected).is_ok_and(|program| {
                script::parse(text).is_ok_and(|original| {
                    program.lists.len() == original.lists.len()
                        && program
                            .lists
                            .iter()
                            .zip(&original.lists)
                            .all(|(left, right)| script::shape(left) == script::shape(right))
                })
            });
        let expansion = Expansion {
            aliases: &self.alias_parse.parse_definitions(MARKER),
            original: text,
            expanded: &expanded,
            seen: &self.alias_seen.definitions(MARKER),
            protected: &protected,
        };
        if !reparses || !wordcode::same_expansion(&zsh, &expansion, &mut self.folder.cache) {
            let reason = match words {
                Some(_) => "zsh reads the expansion otherwise",
                None => "statement not read by the build",
            };
            return Err(Left {
                name: String::new(),
                reason,
            });
        }
        Ok(found)
    }

    fn alias_left(&mut self, cx: &Cx, line: usize, left: Left) {
        let place = match cx.source {
            Some(Origin::File(file)) => format!("{file}:{line}"),
            Some(Origin::Fixed(location)) => location.to_string(),
            None => cx.origin.map_or_else(
                || "generated code".to_string(),
                |origin| origin.display().to_string(),
            ),
        };
        let file = place
            .rsplit_once(':')
            .map_or(place.as_str(), |(file, _)| file);
        let key = match left.name.is_empty() {
            true => file.to_string(),
            false => left.name.clone(),
        };
        if !self.alias_notes.insert((key, left.reason)) {
            return;
        }
        let subject = match left.name.is_empty() {
            true => "aliases".to_string(),
            false => format!("alias {}", left.name),
        };
        let note = format!("{place}: {subject}: {}; not expanded", left.reason);
        let own = match cx.origin {
            Some(origin) => origin.starts_with(&self.root),
            None => !file.starts_with('/') || std::path::Path::new(file).starts_with(&self.root),
        };
        if own {
            self.note(note);
        } else if !self.skipped.contains(&note) {
            self.skipped.push(note);
        }
    }
}

fn literal_name(operand: &str) -> Option<&str> {
    let (name, _) = operand.split_once('=')?;
    (!name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"'\"\\$`".contains(&byte)))
    .then_some(name)
}

fn unquoted_split(operand: &str) -> Option<&str> {
    let mut quote = None;
    for (index, byte) in operand.bytes().enumerate() {
        match (quote, byte) {
            (None, b'\'' | b'"') => quote = Some(byte),
            (Some(open), _) if byte == open => quote = None,
            (None, b'=') => return Some(&operand[..index]),
            _ => {}
        }
    }
    None
}

fn positional(raw: &str, values: &[Option<String>]) -> Option<String> {
    let raw = raw
        .strip_prefix('"')
        .and_then(|raw| raw.strip_suffix('"'))
        .unwrap_or(raw);
    let digits = raw.strip_prefix('$')?;
    let digits = digits
        .strip_prefix('{')
        .and_then(|digits| digits.strip_suffix('}'))
        .unwrap_or(digits);
    let index: usize = digits.parse().ok()?;
    match values.get(index.checked_sub(1)?) {
        Some(value) => value.clone(),
        None => Some(String::new()),
    }
}

fn alias_commands(lists: &[ZshList]) -> Vec<Vec<String>> {
    let mut visits = Vec::new();
    walk::visit(lists, 0, &mut visits);
    visits
        .iter()
        .filter_map(|(_, visit)| match visit {
            Visit::Command(ZshCommand::Simple(simple)) => Some(walk::words(simple)),
            _ => None,
        })
        .filter(|words| matches!(words.first().map(String::as_str), Some("alias" | "unalias")))
        .collect()
}
