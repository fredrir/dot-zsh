use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::Path;

use crate::syntax::{Command, List, Pipe, Simple, Word};

use super::branches::dropped_returns;
use super::defer::Parts;
use super::{Compiler, Cx};
use crate::diag::Diagnostic;
use crate::eval::alias;
use crate::eval::options::Opt;
use crate::integrations::compinit;
use crate::syntax::edits::Edits;
use crate::syntax::script::{Script, Segment};
use crate::syntax::walk;

const OMIT: &str = "# dot-zsh: omit";

impl Compiler {
    pub(super) fn compile_lists(
        &mut self,
        script: &Script,
        edits: &mut Edits,
        cx: &Cx,
        events: bool,
    ) -> bool {
        let lists = &script.program.lists;
        match (self.compinit_window(script, cx), cx.origin) {
            (Some(window), Some(origin)) => {
                let before = &lists[..window.lists.start];
                let ended = self.file_lists(script, before, events, edits, cx);
                let inside = &lists[window.lists.clone()];
                self.parts = Some(Parts::default());
                let (_, names) = self.collect_unit(cx, |this, cx| {
                    this.file_lists(script, inside, events, edits, cx)
                });
                let parts = self.parts.take().unwrap_or_default().upto_compinit(inside);
                self.wrap_window(script, &window, edits, origin, names, parts);
                let rest = &lists[window.lists.end..];
                self.file_lists(script, rest, events, edits, cx) || ended
            }
            _ => self.file_lists(script, lists, events, edits, cx),
        }
    }

    fn file_lists(
        &mut self,
        script: &Script,
        lists: &[List],
        events: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) -> bool {
        let segments = script.segments(lists);
        self.walk_lists(script, lists, segments, events, edits, cx)
    }

    pub(super) fn lists(
        &mut self,
        script: &Script,
        lists: &[List],
        owned: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) -> bool {
        let segments = if owned {
            script.segments(lists)
        } else {
            vec![None; lists.len()]
        };
        self.walk_lists(script, lists, segments, false, edits, cx)
    }

    fn compinit_section(
        &mut self,
        script: &Script,
        lists: &[List],
        segments: &[Option<Segment>],
        cx: &Cx,
    ) -> Option<compinit::Section> {
        match compinit::find(script, lists, segments)? {
            compinit::Found::Section(section) => Some(*section),
            compinit::Found::Unrecognized(fingerprint) => {
                let own = cx.origin.is_none_or(|path| self.inputs.owns(path));
                let place = cx.origin.map(Path::to_path_buf);
                self.report(Diagnostic::DumpChecksKept { place, fingerprint }, own);
                None
            }
        }
    }

    // the section's statements are read as written; the guard is told what held through all of them
    fn guard_section(
        &mut self,
        script: &Script,
        lists: &[List],
        section: &compinit::Section,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let before = self.getent();
        for list in &lists[section.lists.clone()] {
            self.statement(script, list, None, edits, cx);
        }
        let getent = before.filter(|_| before == self.getent());
        if self.progress.state.emulated() {
            return;
        }
        self.use_helper(compinit::HELPERS);
        edits.replace_lines(section.lines.clone(), section.text(getent));
    }

    // one barrier may stand in a list, and what it runs ahead of ends where the list does;
    // the lookups answered for a statement hold for its own text only
    fn walk_lists(
        &mut self,
        script: &Script,
        lists: &[List],
        segments: Vec<Option<Segment>>,
        events: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) -> bool {
        self.drains.push(None);
        self.nest_parts(true);
        let outer = std::mem::take(&mut self.lookups);
        let ended = self.walk_segments(script, lists, segments, events, edits, cx);
        self.lookups = outer;
        self.nest_parts(false);
        let drain = self.drains.pop().flatten();
        self.rejoin(drain);
        ended
    }

    fn walk_segments(
        &mut self,
        script: &Script,
        lists: &[List],
        segments: Vec<Option<Segment>>,
        events: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) -> bool {
        let section = match cx.analysis {
            true => None,
            false => self.compinit_section(script, lists, &segments, cx),
        };
        let single = Self::single_calls(script, lists, &segments, section.as_ref(), cx);
        let definition = |index: usize| single.iter().any(|(definition, ..)| *definition == index);
        let mut ended = false;
        let mut index = 0;
        let mut bodies: BTreeMap<usize, alias::Table> = BTreeMap::new();
        let mut parse = None;
        let mut units = self.progress.ledger.units.len();
        for (position, segment) in segments.into_iter().enumerate() {
            let start = segment
                .as_ref()
                .map_or(index, |segment| segment.lists.start);
            let in_section = section
                .as_ref()
                .filter(|section| section.segments.contains(&position));
            let guarded = in_section.is_some_and(|section| position != section.segments.start);
            units = self.segment_begins(units, lists, start, !guarded);
            if events && in_section.is_none() {
                parse = Some(self.progress.state.alias_table.clone());
            }
            let cx = &cx.parsed_with(parse.as_ref().unwrap_or(cx.parse));
            if let Some(section) = in_section {
                if position == section.segments.start {
                    self.guard_section(script, lists, section, edits, cx);
                }
                index = section.lists.end;
                continue;
            }
            let unreached = ended.then(|| self.progress.effects());
            let dead = cx.in_dead_code();
            let cx = if unreached.is_some() { &dead } else { cx };
            for (definition, _, lines) in single.iter().filter(|(_, call, _)| *call == start) {
                let body = bodies.remove(definition);
                let parse = body.as_ref().unwrap_or(cx.parse);
                self.single_call(script, &lists[*definition], lines, parse, edits, cx);
            }
            match segment {
                Some(segment) => {
                    let range = segment.lists.clone();
                    index = range.end;
                    if omitted(script, &segment) {
                        edits.returns_omitted += dropped_returns(&lists[range], cx);
                        edits.replace_lines(segment.lines.clone(), String::new());
                        continue;
                    }
                    let before = edits.len();
                    let mark = edits.mark();
                    let bytes = script.byte_range(&segment.lines);
                    let whole = bytes.clone();
                    let line = *segment.lines.start();
                    if range.len() == 1 {
                        let (replacement, ends) = self.statement(
                            script,
                            &lists[range.start],
                            Some(&segment.lines),
                            edits,
                            cx,
                        );
                        ended |= ends;
                        match replacement {
                            Some(text) => {
                                edits.replace_lines(segment.lines.clone(), placeholder(text));
                            }
                            None if edits.len() == before && !definition(range.start) => self
                                .text_layer(script, bytes, line, &lists[range.clone()], edits, cx),
                            None => {}
                        }
                    } else {
                        for list in &lists[range.clone()] {
                            let skipped = ended.then(|| self.progress.effects());
                            let cx = if skipped.is_some() { &dead } else { cx };
                            ended |= self.statement(script, list, None, edits, cx).1;
                            match skipped {
                                Some(effects) => self.progress.undo_effects(effects),
                                None => self.guard_in_line(script, list, whole.start, edits, cx),
                            }
                        }
                        self.text_layer(script, bytes, line, &lists[range.clone()], edits, cx);
                    }
                    if definition(range.start) {
                        bodies.insert(range.start, cx.parse.clone());
                    } else {
                        self.alias_segment(script, whole, mark, events, edits, cx);
                    }
                }
                None => {
                    ended |= self.statement(script, &lists[index], None, edits, cx).1;
                    index += 1;
                }
            }
            if let Some(effects) = unreached {
                self.progress.undo_effects(effects);
            }
        }
        ended
    }

    fn statement(
        &mut self,
        script: &Script,
        list: &List,
        lines: Option<&RangeInclusive<usize>>,
        edits: &mut Edits,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        // under another emulation a statement stays as written; where the build does not
        // know which errors end the text there, any statement may be its last
        let emulated = self.progress.state.emulated();
        let read = Cx {
            analysis: cx.analysis || emulated,
            ..cx.at_line(list.line)
        };
        let (cx, lines) = (&read, lines.filter(|_| !emulated));
        self.lookups = self.lookups(script, lines.map(|_| list), cx);
        let place = std::mem::replace(&mut self.place, cx.location());
        let dead = self.dead;
        self.dead |= cx.scope.dead;
        if self.stops_anywhere() {
            self.may_stop();
        }
        let free = self.drains.last().is_some_and(Option::is_none);
        let opened = free.then(|| self.open_barrier(script, list, None, cx));
        let watch = self.watch(list);
        let scanned = self.progress.state.options.get(Opt::HashListAll);
        let result = self.watched(script, list, lines, edits, cx);
        let scans = self.progress.state.options.get(Opt::HashListAll);
        if scanned == Some(true) && scans == Some(false) {
            self.table_shown();
        }
        if !emulated && self.emulation_stays() {
            self.emulation_begins(script, cx);
        }
        self.names_directories();
        self.noticed(watch);
        if let (Some(drain), Some(slot)) =
            (self.close_barrier(opened.flatten()), self.drains.last_mut())
        {
            *slot = Some(drain);
        }
        self.place = place;
        self.dead = dead;
        result
    }

    fn watched(
        &mut self,
        script: &Script,
        list: &List,
        lines: Option<&RangeInclusive<usize>>,
        edits: &mut Edits,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        if list.background {
            // `a && b &` runs `a` here and only `b` in the background
            if let Some(front) = in_front(list) {
                self.watched(script, &front, None, edits, cx);
            }
            self.record_reads(std::slice::from_ref(&List {
                background: false,
                ..list.clone()
            }));
            let text = lines.and_then(|lines| self.regenerated(script, list, lines, cx));
            return (text, false);
        }
        if list.sublist.next.is_some() || list.sublist.negated {
            let before = edits.len();
            let (text, ends) = self.chain(script, list, lines, edits, cx);
            let open = text.is_none() && lines.is_some() && edits.len() == before;
            let text = text.or_else(|| open.then(|| self.guarded_tail(script, list, cx))?);
            return (text, ends);
        }
        let stage = self.last_stage(&list.sublist.pipe);
        if list.sublist.coproc {
            self.record_test(&stage.command);
            return (None, false);
        }
        if list.sublist.pipe.next.is_some() {
            return self.command(script, &stage.command, None, edits, &cx.redirected());
        }
        self.command(script, &list.sublist.pipe.command, lines, edits, cx)
    }

    // zsh runs every stage of a pipeline but the last in a subshell
    pub(super) fn last_stage<'a>(&mut self, pipe: &'a Pipe) -> &'a Pipe {
        let mut stage = pipe;
        while let Some(next) = stage.next.as_deref() {
            self.record_test(&stage.command);
            stage = next;
        }
        stage
    }

    // a `compinit` call that shares its lines with other statements is guarded where it stands
    fn guard_in_line(
        &mut self,
        script: &Script,
        list: &List,
        from: usize,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let (Some(simple), Some(before), Some(text)) = (
            walk::sole_simple(list),
            script.text.get(from..list.span.start),
            script.text.get(list.span.clone()),
        ) else {
            return;
        };
        if !spliced(before, text, simple) {
            return;
        }
        if let Some(call) = self.checked_compinit(simple, true, cx) {
            let end = list.span.start + text.trim_end_matches(AFTER).len();
            edits.replace_bytes(list.span.start..end, call.trim_end().to_string());
        }
    }

    fn guarded_tail(&mut self, script: &Script, list: &List, cx: &Cx) -> Option<String> {
        let (_, rest) = list.sublist.next.as_ref()?;
        let last = rest.next.is_none() && !rest.negated && !rest.coproc && rest.pipe.next.is_none();
        let Command::Simple(simple) = &rest.pipe.command else {
            return None;
        };
        let head = script.text.get(list.span.start..rest.start)?;
        let text = script.text.get(rest.start..list.span.end)?;
        if !spliced(head, text, simple) {
            return None;
        }
        let call = self.checked_compinit(simple, last, cx)?;
        Some(format!("{head}{{\n{call}}}\n"))
    }

    pub(super) fn command(
        &mut self,
        script: &Script,
        cmd: &Command,
        lines: Option<&RangeInclusive<usize>>,
        edits: &mut Edits,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        match cmd {
            Command::Simple(simple) => self.simple(simple, lines.is_some(), cx),
            Command::If(node) => self.branch(script, node, lines, edits, cx),
            Command::For(node) => self.for_loop(script, node, lines, edits, cx),
            Command::Group(body) => (
                None,
                self.lists(script, &body.lists, lines.is_some(), edits, cx),
            ),
            Command::Function(node) => {
                self.function(script, node, lines, edits, cx);
                (None, false)
            }
            Command::Subshell(_) => {
                self.record_test(cmd);
                (None, false)
            }
            Command::Case(node) => {
                self.forget_node(cmd);
                self.case(script, node, edits, cx);
                (None, false)
            }
            Command::While(node) => {
                self.while_loop(script, &node.cond.lists, &node.body.lists, edits, cx);
                (None, false)
            }
            Command::Repeat(node) => {
                self.forget_node(cmd);
                self.while_loop(script, &[], &node.body.lists, edits, cx);
                (None, false)
            }
            Command::Try(node) => {
                let (ends, returned, stopped) = self.without_loop_control(|this| {
                    this.tried(|this| this.lists(script, &node.body.lists, false, edits, cx))
                });
                let ends = self.lists(script, &node.always.lists, false, edits, cx) || ends;
                if returned {
                    self.leaves();
                }
                if stopped {
                    self.may_stop();
                }
                (None, ends)
            }
            Command::Redirected(inner, redirects) => {
                let targets: Vec<&Word> = redirects.iter().map(|to| &to.target).collect();
                self.targets_may_stop(&targets);
                self.forget_node(cmd);
                self.command(script, inner, None, edits, &cx.redirected())
            }
            Command::Time(Some(timed)) => {
                let list = List {
                    sublist: (**timed).clone(),
                    line: cx.line,
                    ..List::of(cmd.clone())
                };
                let lists = std::slice::from_ref(&list);
                (None, self.lists(script, lists, false, edits, cx))
            }
            other => {
                let list = List::of(other.clone());
                if let Command::Arith(expression) = other {
                    self.arithmetic_may_stop(expression.text());
                }
                self.names_may_stop(std::slice::from_ref(&list));
                self.forget(std::slice::from_ref(&list));
                (None, false)
            }
        }
    }
}

// the chain a background list runs in the shell itself: all but its last pipeline
fn in_front(list: &List) -> Option<List> {
    list.sublist.next.as_ref()?;
    let mut front = List {
        background: false,
        ..list.clone()
    };
    let mut node = &mut front.sublist;
    while node.next.as_ref()?.1.next.is_some() {
        node = &mut node.next.as_mut()?.1;
    }
    node.next = None;
    Some(front)
}

const AFTER: [char; 4] = [';', ' ', '\t', '\n'];

// Lines may be put where a call stands only when the call is its words and
// nothing else, and no here-document opened in front of it waits for its
// text, which starts at the next line.
fn spliced(before: &str, call: &str, simple: &Simple) -> bool {
    call.trim_end_matches(AFTER) == walk::words(simple).join(" ") && !before.contains("<<")
}

pub(super) fn placeholder(text: String) -> String {
    if text.trim().is_empty() {
        ":\n".to_string()
    } else {
        text
    }
}

pub(super) fn omitted(script: &Script, segment: &Segment) -> bool {
    let start = *segment.lines.start();
    start > 1 && script.lines(&(start - 1..=start - 1)).trim() == OMIT
}
