//! Aliases as startup code sets them, in source order and deferred code's
//! included, and their expansion in the statements zsh parses with them.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::syntax::{Command, List, Operation, Param, Part, Simple, Word};

use super::arguments::{Arguments, opening};
use super::ledger::{ANY, Key, Namespace, Touch, wild};
use super::rules::Helper;
use super::text::EVAL_FRAMES;
use super::{Compiler, Cx, Origin, RAISE, STOPPED};
use crate::diag::{Diagnostic, Undeferred, Unexpanded, Unknowable};
use crate::eval::alias::{self, Kind, Left};
use crate::eval::expand::{self, Env, Var};
use crate::exec::probe::{self, Expansion};
use crate::syntax::edits::{Edit, Edits};
use crate::syntax::known::Known;
use crate::syntax::script::{self, Script};
use crate::syntax::walk;
use crate::syntax::{self, lexer, quote, scan};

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
    pub(super) fn alias_command(&mut self, command: Known, args: &[Word]) {
        let arguments = Arguments::read(args, &self.progress.state, true);
        if arguments.unknown {
            return self.progress.state.alias_table.forget_all();
        }
        let flags = arguments.flags();
        let operands: Vec<&Word> = arguments.words().collect();
        let suffix = flags.contains('s');
        let values: Vec<Option<String>> = arguments
            .operands
            .iter()
            .map(|operand| operand.value.clone())
            .collect();
        let names: Vec<Option<String>> = operands
            .iter()
            .map(|operand| {
                let state = &self.progress.state;
                let value = |param: &Param| match (&param.operation, param.subscript) {
                    (Operation::None, None) => match state.var(&param.name) {
                        Var::Scalar(value) => Some(value),
                        _ => None,
                    },
                    _ => None,
                };
                alias_name(operand, &value)
                    .or_else(|| literal_name(operand.text()).map(str::to_string))
            })
            .collect();
        let table = &mut self.progress.state.alias_table;
        match command {
            Known::Alias if !flags.contains('L') => {
                let kind = match (suffix, flags.contains('g')) {
                    (true, _) => Kind::Suffix,
                    (false, true) => Kind::Global,
                    (false, false) => Kind::Regular,
                };
                for (value, name) in values.into_iter().zip(names) {
                    match (value, name) {
                        (Some(value), _) => {
                            if let Some((name, text)) = value.split_once('=') {
                                table.define(kind, name, Some(text.to_string()));
                            }
                        }
                        (None, Some(name)) => table.define(kind, &name, None),
                        (None, None) => table.forget_all(),
                    }
                }
            }
            Known::Unalias if flags.contains('a') => table.remove_where(suffix, |_| true),
            Known::Unalias => {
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
            Known::Disable | Known::Enable if flags.contains('a') => {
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

    pub(super) fn record_alias_body(&mut self, names: &[String], body: &[List]) {
        let commands = alias_commands(body);
        for name in names {
            match commands.is_empty() {
                true => self.progress.alias_bodies.remove(name),
                false => self
                    .progress
                    .alias_bodies
                    .insert(name.clone(), commands.clone()),
            };
        }
    }

    pub(super) fn alias_call(&mut self, name: &str, args: &[Word]) -> bool {
        if Helper::parse(name) == Some(Helper::OmzSource)
            && self.helper_ok(Helper::OmzSource)
            && !self.progress.state.omz_alias_styles
        {
            return true;
        }
        let Some(commands) = self.progress.alias_bodies.get(name).cloned() else {
            return false;
        };
        let values: Vec<Option<String>> = args
            .iter()
            .map(|arg| expand::arg(arg, &self.progress.state))
            .collect();
        self.alias_effects(&commands, &values)
    }

    pub(super) fn aliased(&mut self, simple: &Simple, cx: &Cx) -> bool {
        let Some(text) = script::reprint(simple) else {
            return false;
        };
        let Some(words) = lexer::words(&text) else {
            return false;
        };
        let seen = alias::Seen::default();
        if !alias::mentioned(&text, &words, cx.parse, &seen) {
            return false;
        }
        // `sh` and `ksh` expand no alias named as a reserved word, as zsh's own emulation does
        if self.progress.state.emulated() && cx.parse.any_named(lexer::reserved) {
            self.lose("alias", Unknowable::AliasEmulated);
            self.unknown_code();
            self.aliases_may_return(&text, cx);
            return true;
        }
        let expanded = match alias::plan(&text, &words, cx.parse, &seen) {
            Ok(edits) if edits.is_empty() => return false,
            Ok(edits) => alias::apply(&text, &edits, false),
            Err(left) => {
                self.lose(
                    &format!("alias {}", left.name),
                    Unknowable::Alias(left.reason),
                );
                self.unknown_code();
                self.aliases_may_return(&text, cx);
                return true;
            }
        };
        match Script::parse(expanded) {
            Ok(script) => {
                let none = alias::Table::default();
                let inner = Cx {
                    analysis: true,
                    ..cx.parsed_with(&none)
                };
                let lists = &script.program.lists;
                self.lists(&script, lists, false, &mut Edits::default(), &inner);
                self.alias_may_return(Some(&script), cx);
            }
            Err(_) => {
                self.unknown_code();
                self.alias_may_return(None, cx);
            }
        }
        true
    }

    pub(super) fn alias_unfollowed(&mut self, lists: &[List]) {
        let commands = alias_commands(lists);
        if !commands.is_empty() && !self.alias_effects(&commands, &[]) {
            self.progress.state.alias_table.forget_all();
        }
    }

    // the aliases the `alias` and `unalias` commands of a body set and remove, run with `called` as its arguments
    fn alias_effects(&mut self, commands: &[Vec<Word>], called: &[Option<String>]) -> bool {
        let resolve = |raw: &Word, state: &crate::eval::state::State| {
            positional(raw, called).or_else(|| expand::arg(raw, state))
        };
        let first = |operand: &Word| opening(operand, &|param| argument(param, called));
        let mut names = Vec::new();
        for words in commands {
            let Some((command, operands)) = words.split_first() else {
                continue;
            };
            let command = walk::named(command.text());
            let mut flags = String::new();
            let mut ended = false;
            for operand in operands {
                match resolve(operand, &self.progress.state) {
                    _ if ended => {}
                    Some(flag) if flag.len() > 1 && flag.starts_with(['-', '+']) => {
                        ended |= flag == "--";
                        flags.push_str(&flag[1..]);
                        continue;
                    }
                    None if matches!(first(operand), None | Some('-' | '+')) => return false,
                    _ => {}
                }
                ended = true;
                let raw = match command {
                    _ if flags.contains('L') => continue,
                    Some(Known::Alias) => {
                        let whole = resolve(operand, &self.progress.state);
                        let name = match whole.as_deref().map(|whole| whole.split_once('=')) {
                            Some(Some((name, _))) => Some(name.to_string()),
                            Some(None) => continue,
                            None => alias_name(operand, &|_| None),
                        };
                        match name {
                            Some(name) => {
                                names.push((name, Ok(alias_kind(&flags))));
                                continue;
                            }
                            None if operand.text().contains('=') => return false,
                            None => continue,
                        }
                    }
                    _ if flags.contains(['a', 'm']) => return false,
                    _ => operand.clone(),
                };
                let kind = match (command, flags.contains('s'), flags.contains('g')) {
                    (Some(Known::Unalias), suffix, _) => Err(suffix),
                    (_, true, _) => Ok(Kind::Suffix),
                    (_, false, true) => Ok(Kind::Global),
                    _ => Ok(Kind::Regular),
                };
                match resolve(&raw, &self.progress.state) {
                    Some(alias) => names.push((alias, kind)),
                    None => return false,
                }
            }
        }
        for (alias, kind) in names {
            let table = &mut self.progress.state.alias_table;
            match kind {
                Ok(kind) => table.define(kind, &alias, None),
                Err(suffix) => table.maybe_remove(suffix, &alias),
            }
        }
        true
    }

    pub(super) fn alias_option(&mut self, command: Option<Known>, args: &[Word]) {
        let values: Vec<Option<String>> = args
            .iter()
            .map(|arg| expand::arg(arg, &self.progress.state))
            .collect();
        let option = &mut self.progress.state.alias_table.option;
        match command {
            Some(command @ (Known::Setopt | Known::Unsetopt)) => {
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
                    *option = Some(set == (command == Known::Setopt));
                }
            }
            Some(Known::Emulate) => {
                let words: Option<Vec<String>> = values.into_iter().collect();
                match words {
                    Some(words) if !words.iter().any(|word| word == "-c") => {
                        emulated(&words, option);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn alias_touches(&mut self, touches: &[(Touch, Key)], applied: bool) {
        for (touch, (kind, name)) in touches {
            if *touch == Touch::Call {
                continue;
            }
            let table = &mut self.progress.state.alias_table;
            match *kind {
                Namespace::Alias if applied => {}
                Namespace::Alias if wild(name) => table.forget_all(),
                Namespace::Alias => table.forget(name),
                Namespace::Option if name == ANY || name == "aliases" => table.option = None,
                Namespace::Var if TABLES.contains(&name.as_str()) => table.forget_all(),
                Namespace::Var if name == "options" => table.option = None,
                _ => {}
            }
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
        if cx.analysis || cx.scope.dead {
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
        let nested: Vec<Edit> = edits
            .aliases
            .iter()
            .filter(|edit| range.start <= edit.range.start && edit.range.end <= range.end)
            .map(|edit| edit.shifted_back(range.start))
            .collect();
        let text = &script.text[range.clone()];
        let outside = |edit: &Edit| {
            let edit = edit.range.start + range.start..edit.range.end + range.start;
            !handled
                .iter()
                .any(|done| done.start < edit.end && edit.start < done.end)
        };
        let replaced = edits.replaced_since(mark);
        let rewritten = self.alias_rewrite(text, &nested, outside, cx.parse);
        let expanded: Vec<&Edit> = rewritten.iter().flatten().chain(&nested).collect();
        self.read_where_left(text, &expanded, cx.parse);
        match rewritten {
            Ok(found) => edits
                .aliases
                .extend(found.iter().map(|edit| edit.shifted(range.start))),
            Err(left)
                if event
                    && !replaced
                    && !cx.scope.deferral_suspended
                    && runtime_parse_fits(text, &left, cx) =>
            {
                if !defines_function(text) {
                    self.aliases_may_return(text, cx);
                }
                self.runtime_parse(text, range, edits);
            }
            Err(left) => {
                if event && !replaced && runtime_parse_fits(text, &left, cx) {
                    let lost = self.progress.diagnostics.unknown_after() > 0
                        && !self.progress.state.knows();
                    let reason = match lost {
                        true => Undeferred::Unread,
                        false => Undeferred::Aliases(left.reason),
                    };
                    self.progress.ledger.spoiled = Some(reason);
                }
                self.read_plain_words(text);
                let line = script.text[..range.start].matches('\n').count() + 1;
                self.alias_left(cx, line, text, &left);
            }
        }
    }

    // zsh expands a global alias where the build does not: as an element of an array, as the
    // word a redirection names. One written more often than the build expanded it is read where
    // the statement stands.
    fn read_where_left(&mut self, text: &str, expanded: &[&Edit], parse: &alias::Table) {
        let named: Vec<&str> = parse
            .anywhere()
            .filter(|name| text.contains(name))
            .collect();
        if named.is_empty() {
            return;
        }
        let program = script::parse(text).ok();
        let left = |name: &&str| {
            let expanded = expanded.iter();
            let expanded = expanded.filter(|edit| text.get(edit.range.clone()) == Some(*name));
            let written = program
                .as_ref()
                .map(|program| walk::written(&program.lists, name));
            written.is_none_or(|written| written > expanded.count())
        };
        let names: Vec<String> = named.into_iter().filter(left).map(str::to_string).collect();
        for name in names {
            self.touch(Touch::Call, (Namespace::Alias, name));
        }
    }

    /// Whether the statement is one zsh may have to read when it runs, for an
    /// alias the build knows on some paths only. An edit of its text would keep
    /// it from being left to zsh that way.
    pub(super) fn read_at_runtime(&self, text: &str, cx: &Cx) -> bool {
        !cx.scope.deferral_suspended
            && lexer::words(text).is_some_and(|words| {
                alias::plan(text, &words, cx.parse, &self.sticky.alias_seen)
                    .is_err_and(|left| runtime_parse_fits(text, &left, cx))
            })
    }

    // a statement left for zsh to read is read with the aliases there are when it runs
    fn read_plain_words(&mut self, text: &str) {
        let words: BTreeSet<String> = lexer::words(text)
            .unwrap_or_default()
            .into_iter()
            .filter(|word| word.plain)
            .map(|word| text[word.range].to_string())
            .collect();
        for word in words {
            self.touch(Touch::Call, (Namespace::Alias, word));
        }
    }

    fn runtime_parse(&mut self, text: &str, range: Range<usize>, edits: &mut Edits) {
        self.read_plain_words(text);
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
        if cx.analysis || cx.scope.dead {
            return text;
        }
        match self.alias_rewrite(&text, &[], |_| true, cx.parse) {
            Ok(found) => alias::apply(&text, &found, true),
            Err(left) => {
                self.alias_left(cx, cx.line, &text, &left);
                text
            }
        }
    }

    fn alias_rewrite(
        &mut self,
        text: &str,
        nested: &[Edit],
        keep: impl Fn(&Edit) -> bool,
        parse: &alias::Table,
    ) -> Result<Vec<Edit>, Left> {
        let words = lexer::words(text);
        let mentioned = match &words {
            Some(words) => alias::mentioned(text, words, parse, &self.sticky.alias_seen),
            None => alias::mentioned_anywhere(text, parse, &self.sticky.alias_seen),
        };
        if !mentioned && nested.is_empty() {
            return Ok(Vec::new());
        }
        let Some(zsh) = self.inputs.zsh() else {
            return Err(Left {
                name: String::new(),
                reason: Unexpanded::NoZsh,
            });
        };
        let found: Vec<Edit> = match &words {
            Some(words) => alias::plan(text, words, parse, &self.sticky.alias_seen)?
                .into_iter()
                .filter(|edit| keep(edit))
                .collect(),
            None => Vec::new(),
        };
        let mut all: Vec<Edit> = nested
            .iter()
            .cloned()
            .chain(found.iter().cloned())
            .collect();
        all.sort_by_key(|edit| edit.range.start);
        let expanded = alias::apply(text, &all, false);
        let protected = alias::apply(text, &all, true);
        let reparses = protected == text
            || script::parse(&protected).is_ok_and(|program| {
                script::parse(text)
                    .is_ok_and(|original| syntax::same_shape(&program.lists, &original.lists))
            });
        let expansion = Expansion {
            aliases: &parse.parse_definitions(MARKER),
            original: text,
            expanded: &expanded,
            seen: &self.sticky.alias_seen.definitions(MARKER),
            protected: &protected,
        };
        if !reparses || !probe::same_expansion(zsh, &expansion, &mut self.folder) {
            let reason = match words {
                Some(_) => Unexpanded::ReadOtherwise,
                None => Unexpanded::NotRead,
            };
            return Err(Left {
                name: String::new(),
                reason,
            });
        }
        Ok(found)
    }

    fn alias_left(&mut self, cx: &Cx, line: usize, text: &str, left: &Left) {
        let after_loss =
            self.progress.diagnostics.unknown_after() > 0 && !self.progress.state.knows();
        let named;
        let left = match after_loss && !cx.parse.names(&left.name) {
            false => left,
            true => {
                let words = lexer::words(text).unwrap_or_default();
                let Some(word) = words
                    .iter()
                    .filter(|word| word.plain)
                    .find(|word| cx.parse.expands_at(&text[word.range.clone()], word.command))
                    .map(|word| &text[word.range.clone()])
                else {
                    return;
                };
                named = Left {
                    name: word.to_string(),
                    reason: left.reason,
                };
                &named
            }
        };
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
        if !self.progress.alias_notes.insert((key, left.reason)) {
            return;
        }
        let own = match cx.origin {
            Some(origin) => self.inputs.owns(origin),
            None => !file.starts_with('/') || self.inputs.owns(std::path::Path::new(file)),
        };
        let alias = (!left.name.is_empty()).then(|| left.name.clone());
        let diagnostic = Diagnostic::AliasNotExpanded {
            place,
            alias,
            reason: left.reason,
        };
        self.progress.diagnostics.push(diagnostic, own);
    }
}

fn runtime_parse_fits(text: &str, left: &Left, cx: &Cx) -> bool {
    if !left.reason.varies() || cx.scope.loops > 0 {
        return false;
    }
    let (Ok(program), Some(_)) = (script::parse(text), lexer::words(text)) else {
        return false;
    };
    if !scan::within(&program.lists, 0).zero_refs.is_empty() {
        return false;
    }
    if walk::file_returns(&program.lists) != Some(0) {
        return false;
    }
    defines_function(text) || !EVAL_FRAMES.iter().any(|name| text.contains(name))
}

fn defines_function(text: &str) -> bool {
    script::parse(text).is_ok_and(|program| {
        matches!(program.lists.as_slice(), [list]
            if matches!(walk::sole(list), Some(Command::Function(node)) if !node.is_anonymous()))
    })
}

fn literal_name(operand: &str) -> Option<&str> {
    let (name, _) = operand.split_once('=')?;
    (!name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"'\"\\$`{}*?[]~".contains(&byte)))
    .then_some(name)
}

// zsh splits an `alias` operand at its first `=` after quote removal
fn alias_name(operand: &Word, value: &dyn Fn(&Param) -> Option<String>) -> Option<String> {
    let mut name = String::new();
    for part in &operand.parts()?.list {
        let ended = match part {
            Part::Text { text, .. } => take(&mut name, &quote::unquoted(text)?),
            Part::Quoted(text) => take(&mut name, text),
            Part::Double(inner) => {
                let mut ended = false;
                for part in inner {
                    ended = match part {
                        Part::Quoted(text) => take(&mut name, text),
                        Part::Param(param) => take(&mut name, &value(param)?),
                        _ => return None,
                    };
                    if ended {
                        break;
                    }
                }
                ended
            }
            Part::Param(param) => take(&mut name, &value(param)?),
            Part::Unknown => return None,
        };
        if ended {
            return Some(name);
        }
    }
    None
}

fn alias_kind(flags: &str) -> Kind {
    match (flags.contains('s'), flags.contains('g')) {
        (true, _) => Kind::Suffix,
        (false, true) => Kind::Global,
        (false, false) => Kind::Regular,
    }
}

fn take(name: &mut String, text: &str) -> bool {
    match text.split_once('=') {
        Some((head, _)) => {
            name.push_str(head);
            true
        }
        None => {
            name.push_str(text);
            false
        }
    }
}

// a positional parameter of the call, where the body is run with arguments
fn argument(param: &Param, called: &[Option<String>]) -> Option<String> {
    let plain = param.subscript.is_none() && matches!(param.operation, Operation::None);
    let index: usize = param
        .name
        .parse()
        .ok()
        .filter(|_| plain && !called.is_empty())?;
    called
        .get(index.checked_sub(1)?)
        .cloned()
        .unwrap_or(Some(String::new()))
}

fn positional(raw: &Word, values: &[Option<String>]) -> Option<String> {
    let index = expand::positional(raw)?;
    match values.get(index.checked_sub(1)?) {
        Some(value) => value.clone(),
        None => Some(String::new()),
    }
}

/// The `aliases` option as the words of `emulate` leave it: on under every
/// emulation, unless one of them switches it.
pub(super) fn emulated(words: &[String], option: &mut Option<bool>) {
    if words.iter().any(|word| !word.starts_with(['-', '+'])) {
        *option = Some(true);
    }
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        if matches!(word.as_str(), "-o" | "+o") {
            let name = rest.next().map(|name| name.replace('_', "").to_lowercase());
            match name.as_deref() {
                Some("aliases") => *option = Some(word == "-o"),
                Some("noaliases") => *option = Some(word == "+o"),
                _ => {}
            }
        }
    }
}

fn alias_commands(lists: &[List]) -> Vec<Vec<Word>> {
    let visits = walk::commands(lists);
    visits
        .iter()
        .filter_map(|(_, visit)| match visit {
            Command::Simple(simple) => Some(walk::invoked(&simple.words).to_vec()),
            _ => None,
        })
        .filter(|words| {
            matches!(
                words.first().and_then(|word| walk::named(word.text())),
                Some(Known::Alias | Known::Unalias)
            )
        })
        .collect()
}
