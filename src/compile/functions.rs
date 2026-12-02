use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::Path;

use crate::syntax::{Command, Function as Definition, List};

use super::statements::omitted;
use super::{Compiler, Cx, Mode};
use crate::diag::Redefinition;
use crate::eval::alias;
use crate::eval::expand::{self, Opaque};
use crate::eval::state::Function;
use crate::integrations::compinit;
use crate::syntax::edits::Edits;
use crate::syntax::known::Known;
use crate::syntax::script::{Script, Segment};
use crate::syntax::walk;

impl Compiler {
    pub(super) fn single_calls(
        script: &Script,
        lists: &[List],
        segments: &[Option<Segment>],
        section: Option<&compinit::Section>,
        cx: &Cx,
    ) -> Vec<(usize, usize, RangeInclusive<usize>)> {
        if cx.analysis {
            return Vec::new();
        }
        let mut starts = BTreeMap::new();
        let mut index = 0;
        for segment in segments {
            let end = segment
                .as_ref()
                .map_or(index + 1, |segment| segment.lists.end);
            starts.insert(index, segment.as_ref());
            index = end;
        }
        let open = |index: &usize| {
            starts.get(index).is_some_and(|segment| {
                segment.is_none_or(|segment| !omitted(script, segment))
                    && section.is_none_or(|section| !section.lists.contains(index))
            })
        };
        single_calls(lists, &script.text)
            .into_iter()
            .filter(|(definition, call)| open(definition) && open(call))
            .filter_map(|(definition, call)| {
                let segment = starts.get(&definition).copied().flatten()?;
                (segment.lists.len() == 1).then(|| (definition, call, segment.lines.clone()))
            })
            .collect()
    }

    pub(super) fn single_call(
        &mut self,
        script: &Script,
        list: &List,
        lines: &RangeInclusive<usize>,
        parse: &alias::Table,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let Some(Command::Function(node)) = walk::sole(list) else {
            return;
        };
        let cx = &cx.parsed_with(parse);
        let range = script.byte_range(lines);
        let before = edits.len();
        let mark = edits.mark();
        edits.functions.push(range.clone());
        let saved = self.progress.state.clone();
        let body = Cx {
            mode: Mode::Function,
            origin: None,
            analysis: false,
            ..*cx
        };
        self.progress.state.push_frame();
        self.alias_exit_frame(|this| {
            this.lists(script, &node.body.lists, *lines.end(), true, edits, &body)
        });
        self.progress.state = saved;
        if edits.len() == before {
            let lists = std::slice::from_ref(list);
            self.text_layer(script, range.clone(), *lines.start(), lists, edits, cx);
        }
        self.alias_segment(script, range, mark, false, edits, cx);
    }

    pub(super) fn function(
        &mut self,
        script: &Script,
        node: &Definition,
        lines: Option<&RangeInclusive<usize>>,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        if !node.is_anonymous() {
            self.check_aliases(script, node, cx);
            self.sticky.emulation_changed |= walk::changes_emulation_in(&node.body.lists, true);
            let function = Function {
                file: cx.origin.map(Path::to_path_buf).unwrap_or_default(),
                fingerprint: node.fingerprint(),
            };
            let names: Vec<String> = node
                .names
                .iter()
                .map(|name| name.text().to_string())
                .collect();
            self.record_alias_body(&names, &node.body.lists);
            for name in names {
                self.record_function(&name, &node.body.lists);
                self.progress.state.functions.insert(name, function.clone());
            }
            if !cx.analysis
                && let Some(location) = cx.location()
            {
                self.define(
                    node.names.iter().map(|name| name.text().to_string()),
                    &location,
                );
            }
            return;
        }
        if let Some(lines) = lines {
            edits.functions.push(script.byte_range(lines));
        }
        let body = Cx {
            mode: Mode::Function,
            origin: None,
            ..*cx
        };
        self.progress.state.push_frame();
        let option = self.progress.state.alias_table.option;
        let (last, owned) = (lines.map_or(0, |lines| *lines.end()), lines.is_some());
        let (_, exits) = self.alias_exit_frame(|this| {
            this.lists(script, &node.body.lists, last, owned, edits, &body)
        });
        self.join_alias_exits(exits);
        if walk::sets_local_options(&node.body.lists) {
            self.progress.state.alias_table.option = option;
        }
        self.progress.state.pop_frame();
    }

    fn check_aliases(&mut self, script: &Script, node: &Definition, cx: &Cx) {
        let line = script.text.lines().nth(cx.line.saturating_sub(1));
        for name in node.names.iter().map(|name| name.text().to_string()) {
            if self.progress.state.aliases.contains(&name)
                && !line.is_some_and(|line| walk::defines_with_keyword(line, &name))
            {
                let place = cx
                    .location()
                    .or_else(|| cx.origin.map(|origin| origin.display().to_string()))
                    .unwrap_or_else(|| "generated code".to_string());
                self.progress.redefined.push(Redefinition { place, name });
            }
        }
    }
}

fn single_calls(lists: &[List], source: &str) -> Vec<(usize, usize)> {
    let next_run =
        |from: usize| (from..lists.len()).find(|&index| defined(&lists[index]).is_none());
    let mut out = Vec::new();
    for (definition, list) in lists.iter().enumerate() {
        let Some(node) = defined(list).filter(|node| !node.is_anonymous()) else {
            continue;
        };
        let [name] = node.names.as_slice() else {
            continue;
        };
        let name = name.text().to_string();
        let Some(call) = next_run(definition + 1) else {
            continue;
        };
        let Some(removal) = next_run(call + 1) else {
            continue;
        };
        let redefined = lists[definition + 1..removal]
            .iter()
            .filter_map(defined)
            .any(|node| node.names.iter().any(|other| other.text() == name));
        let Some(removed) = removal_mentions(&lists[removal], &name) else {
            continue;
        };
        let leaves = walk::contains_loop_control(&lists[call..=call])
            || walk::contains_word(&lists[call..=call], "exit");
        if !redefined
            && !leaves
            && first_command(&lists[call]).as_deref() == Some(name.as_str())
            && source.matches(name.as_str()).count() == 2 + removed
        {
            out.push((definition, call));
        }
    }
    out
}

fn defined(list: &List) -> Option<&Definition> {
    match walk::sole(list)? {
        Command::Function(node) => Some(node),
        _ => None,
    }
}

fn first_command(list: &List) -> Option<String> {
    let pipe = &list.sublist.pipe;
    match &pipe.command {
        Command::Simple(simple)
            if !list.background && pipe.next.is_none() && simple.assigns.is_empty() =>
        {
            simple.words.first().map(|word| word.text().to_string())
        }
        _ => None,
    }
}

fn removal_mentions(list: &List, name: &str) -> Option<usize> {
    let simple = walk::sole_simple(list).filter(|simple| simple.assigns.is_empty())?;
    let words = walk::words(simple);
    let (command, args) = words.split_first()?;
    let flags: String = args
        .iter()
        .filter(|arg| arg.starts_with('-'))
        .flat_map(|arg| arg.chars().skip(1))
        .collect();
    let removes = match Known::parse(command) {
        Some(Known::Unfunction) => true,
        Some(Known::Unset) => flags.contains('f'),
        _ => false,
    };
    if !removes {
        return None;
    }
    let matches = |arg: &String| {
        let Some(value) = expand::scalar(arg, &Opaque) else {
            return false;
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || "_-.:+*?[]!".contains(c);
        match flags.contains('m') {
            true => {
                value.chars().all(plain)
                    && glob::Pattern::new(&value).is_ok_and(|pattern| pattern.matches(name))
            }
            false => value == name,
        }
    };
    args.iter()
        .filter(|arg| !arg.starts_with('-'))
        .any(matches)
        .then(|| words.iter().map(|word| word.matches(name).count()).sum())
}

#[cfg(test)]
#[path = "../../tests/unit/compile/functions_tests.rs"]
mod tests;
