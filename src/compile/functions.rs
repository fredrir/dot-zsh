use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::Path;
use std::rc::Rc;

use crate::syntax::{Command, Function as Definition, List, Word};

use super::ledger::OptionMark;
use super::statements::omitted;
use super::{Compiler, Cx, Mode};
use crate::diag::{Redefinition, Unknowable};
use crate::eval::alias;
use crate::eval::expand::{self, Env, Opaque};
use crate::eval::options::Opt;
use crate::eval::state::{Function, State};
use crate::integrations::compinit;
use crate::syntax::edits::Edits;
use crate::syntax::known::Known;
use crate::syntax::scan::{self, ZeroForm};
use crate::syntax::script::{self, Script, Segment};
use crate::syntax::walk;

const CALLS: usize = 8;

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
        let dead = std::mem::replace(&mut self.dead, true);
        self.body(|this| this.lists(script, &node.body.lists, true, edits, &body));
        self.dead = dead;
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
            if self.sticky.calls.is_empty() {
                self.check_aliases(script, node, cx);
            }
            self.sticky.emulation_changed |= walk::changes_emulation_in(&node.body.lists, true);
            let function = Function {
                file: cx.origin.map(Path::to_path_buf).unwrap_or_default(),
                fingerprint: node.fingerprint(),
                body: node.body.lists.as_slice().into(),
                under: self.defines_under(),
            };
            let Some(names) = self.defined_names(node) else {
                self.progress.state.forget_functions();
                return;
            };
            self.record_alias_body(&names, &node.body.lists);
            for name in &names {
                self.record_function(name, &node.body.lists);
                self.progress.state.define_function(name, function.clone());
                if let Some(signal) = name.strip_prefix("TRAP") {
                    self.trap_function(name, signal, &node.body.lists, cx);
                }
            }
            if !cx.analysis
                && let Some(location) = cx.location()
            {
                self.define(names, &location);
            }
            return;
        }
        if let Some(lines) = lines.filter(|_| !node.prompted_from_outside()) {
            edits.functions.push(script.byte_range(lines));
        }
        let owned = lines.is_some() && !names_file(&node.body.lists);
        self.anonymous(script, node, owned, edits, cx);
    }

    // The names a definition gives its function: each as zsh reads the word,
    // without its quotes and with what it expands to. None when the build
    // cannot read one, and then any name may be the function.
    fn defined_names(&self, node: &Definition) -> Option<Vec<String>> {
        let state = &self.progress.state;
        let read = |name: &Word| {
            let text = name.text();
            match text.contains(['$', '`', '\'', '"', '\\']) {
                true => expand::arg(&script::word(text), state),
                false => Some(text.to_string()),
            }
        };
        node.names.iter().map(read).collect()
    }

    /// Runs the body of an anonymous function where it stands; `owned` lets its lines be rewritten.
    pub(super) fn anonymous(
        &mut self,
        script: &Script,
        node: &Definition,
        owned: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let body = Cx {
            mode: Mode::Function,
            origin: None,
            ..*cx
        };
        let arguments = node.arguments.iter().flatten();
        let values = arguments
            .map(|argument| expand::words(argument, &self.progress.state))
            .collect::<Option<Vec<_>>>()
            .map(|values| values.concat());
        let options = self.progress.ledger.option_mark();
        let stops = self.calling();
        self.enter_function();
        self.progress.state.set_positional(values);
        self.progress.state.set_zero(Some("(anon)".to_string()));
        let option = self.progress.state.alias_table.option;
        self.with_exit_traps(&body, |this| {
            this.without_loop_control(|this| {
                this.body(|this| this.lists(script, &node.body.lists, owned, edits, &body))
            })
        });
        if walk::sets_local_options(&node.body.lists) {
            self.progress.state.alias_table.option = option;
        }
        self.leave_function(&options);
        self.called(stops);
    }

    // zsh puts every option back when a function returns with `local_options` set
    fn leave_function(&mut self, options: &OptionMark) {
        if self.progress.state.option(Opt::LocalOptions) == Some(true) {
            self.progress.ledger.undo_options(options);
        }
        self.leave_scope();
        self.progress.state.pop_frame();
    }

    pub(super) fn callable(&self, name: &str) -> Option<Rc<[List]>> {
        let calls = &self.sticky.calls;
        if calls.len() >= CALLS || calls.iter().any(|call| call == name) {
            return None;
        }
        let state = &self.progress.state;
        let function = state
            .functions
            .get(name)
            .filter(|_| !state.opaque(name, true))?;
        Some(function.body.clone()).filter(|body| !body.is_empty())
    }

    /// Runs `run` for a name the paths that lead here do not agree on: once
    /// for each body the function may have, with that function defined, and
    /// once with no function where it may be none. The paths join behind
    /// it. `run` tells whether it ended the code around it, and this tells
    /// whether every case did. None for a name that is one thing on every
    /// path, or that may be a function the build has not read.
    pub(super) fn each_case(
        &mut self,
        name: &str,
        mut run: impl FnMut(&mut Self) -> bool,
    ) -> Option<bool> {
        let perhaps = self.progress.state.perhaps(name)?.clone();
        let before = self.progress.state.clone();
        let absent = perhaps.absent.then_some(None);
        let mut after: Option<State> = None;
        let mut ends = true;
        for case in perhaps.bodies.into_iter().map(Some).chain(absent) {
            self.progress.state = before.clone();
            match case {
                Some(body) => self.progress.state.define_function(name, body),
                None => self.progress.state.remove_function(name),
            }
            let ended = run(self);
            ends &= ended;
            match &mut after {
                _ if ended => {}
                Some(joined) => joined.merge(&self.progress.state),
                None => after = Some(self.progress.state.clone()),
            }
        }
        if let Some(after) = after {
            self.progress.state = after;
        }
        Some(ends)
    }

    pub(super) fn call(&mut self, name: &str, lists: &[List], args: &[Word], cx: &Cx) {
        let Ok(script) = Script::parse(String::new()) else {
            return;
        };
        let values = args
            .iter()
            .map(|arg| expand::words(arg, &self.progress.state))
            .collect::<Option<Vec<_>>>()
            .map(|values| values.concat());
        let body = Cx {
            mode: Mode::Function,
            origin: None,
            analysis: true,
            ..*cx
        };
        self.sticky.calls.push(name.to_string());
        let options = self.progress.ledger.option_mark();
        let stops = self.calling();
        self.enter_function();
        self.progress.state.set_positional(values);
        self.progress.state.set_zero(Some(name.to_string()));
        let option = self.progress.state.alias_table.option;
        self.with_exit_traps(&body, |this| {
            this.without_loop_control(|this| {
                this.body(|this| this.lists(&script, lists, false, &mut Edits::default(), &body))
            })
        });
        if walk::sets_local_options(lists) {
            self.progress.state.alias_table.option = option;
        }
        self.leave_function(&options);
        self.called(stops);
        self.sticky.calls.pop();
    }

    fn with_exit_traps<R>(&mut self, cx: &Cx, run: impl FnOnce(&mut Self) -> R) -> R {
        self.sticky.exit_traps.push(Vec::new());
        let result = run(self);
        let traps = self.sticky.exit_traps.pop().unwrap_or_default();
        let inner = Cx {
            analysis: true,
            ..*cx
        };
        for code in traps {
            let Ok(script) = Script::parse(code) else {
                self.lose("trap", Unknowable::Unparsed);
                self.unknown_code();
                continue;
            };
            let lists = &script.program.lists;
            self.body(|this| this.lists(&script, lists, false, &mut Edits::default(), &inner));
        }
        result
    }

    pub(super) fn exit_trap(&mut self, args: &[Word]) -> bool {
        // `sh` and `ksh` run it when the shell exits, not where the function ends
        if self.progress.state.emulated() {
            return false;
        }
        let Some((code, signals)) = args.split_first() else {
            return false;
        };
        let signals: Vec<Option<String>> = signals
            .iter()
            .map(|signal| expand::arg(signal, &self.progress.state))
            .collect();
        let exits = signals
            .iter()
            .any(|signal| matches!(signal.as_deref(), Some("EXIT" | "0")));
        let runs = signals
            .iter()
            .any(|signal| matches!(signal.as_deref(), None | Some("DEBUG" | "ZERR" | "ERR")));
        let code = expand::arg(code, &self.progress.state).filter(|code| code != "-");
        let dead = self.dead;
        match (self.sticky.exit_traps.last_mut(), code) {
            (Some(traps), Some(code)) if exits && !runs => {
                if !dead {
                    traps.push(code);
                }
                true
            }
            _ => false,
        }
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

// A file's name asked of the prompt is rewritten for the function as a whole,
// which happens only while none of its lines was rewritten alone.
fn names_file(body: &[List]) -> bool {
    let refs = scan::within(body, 0).zero_refs;
    refs.iter()
        .any(|zero| zero.form == ZeroForm::Prompt { file: true })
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
        let leaves = walk::runs(
            &lists[call..=call],
            &["break", "continue", "return", "exit"],
        );
        // a body that sets an emulation is zsh's to read as it runs, line by line
        let emulates = walk::runs(&node.body.lists, &["emulate"]);
        if !redefined
            && !leaves
            && !emulates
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
    let words = &simple.words;
    let (command, args) = words.split_first()?;
    let flags: String = args
        .iter()
        .map(Word::text)
        .filter(|arg| arg.starts_with('-'))
        .flat_map(|arg| arg.chars().skip(1))
        .collect();
    let removes = match Known::parse(command.text()) {
        Some(Known::Unfunction) => true,
        Some(Known::Unset) => flags.contains('f'),
        _ => false,
    };
    if !removes {
        return None;
    }
    let matches = |arg: &&Word| {
        let Some(value) = expand::arg(arg, &Opaque) else {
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
        .filter(|arg| !arg.text().starts_with('-'))
        .any(|arg| matches(&arg))
        .then(|| {
            words
                .iter()
                .map(|word| word.text().matches(name).count())
                .sum()
        })
}

#[cfg(test)]
#[path = "../../tests/unit/compile/functions_tests.rs"]
mod tests;
