use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use crate::syntax::{Command, List};

use super::branches::dropped_returns;
use super::{Compiler, Cx};
use crate::eval::alias;
use crate::integrations::compinit;
use crate::syntax::edits::Edits;
use crate::syntax::script::{self, Script, Segment};
use crate::syntax::walk;

const OMIT: &str = "# dot-zsh: omit";

impl Compiler {
    pub(super) fn compile_lists(
        &mut self,
        script: &Script,
        edits: &mut Edits,
        cx: &Cx,
        events: bool,
    ) {
        let lists = &script.program.lists;
        match (self.compinit_window(script, cx), cx.origin) {
            (Some(window), Some(origin)) => {
                let (start, end) = (*window.lines.start(), *window.lines.end());
                let before = &lists[..window.lists.start];
                self.file_lists(script, before, start - 1, events, edits, cx);
                let inside = &lists[window.lists.clone()];
                let (_, names) = self.collect_unit(cx, |this, cx| {
                    this.file_lists(script, inside, end, events, edits, cx)
                });
                self.wrap_window(script, &window, edits, origin, names);
                let rest = &lists[window.lists.end..];
                self.file_lists(script, rest, script.line_count(), events, edits, cx);
            }
            _ => {
                self.file_lists(script, lists, script.line_count(), events, edits, cx);
            }
        }
    }

    fn file_lists(
        &mut self,
        script: &Script,
        lists: &[List],
        last: usize,
        events: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) -> bool {
        let segments = script.segments(lists, last);
        self.walk_lists(script, lists, segments, events, edits, cx)
    }

    pub(super) fn lists(
        &mut self,
        script: &Script,
        lists: &[List],
        last: usize,
        owned: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) -> bool {
        let segments = if owned {
            script.segments(lists, last)
        } else {
            vec![None; lists.len()]
        };
        self.walk_lists(script, lists, segments, false, edits, cx)
    }

    fn walk_lists(
        &mut self,
        script: &Script,
        lists: &[List],
        segments: Vec<Option<Segment>>,
        events: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) -> bool {
        let section = if cx.analysis {
            None
        } else {
            compinit::find(script, lists, &segments)
        };
        let single = Self::single_calls(script, lists, &segments, section.as_ref(), cx);
        let definition = |index: usize| single.iter().any(|(definition, ..)| *definition == index);
        let mut ended = false;
        let mut index = 0;
        let mut bodies: BTreeMap<usize, alias::Table> = BTreeMap::new();
        let mut parse = None;
        for (position, segment) in segments.into_iter().enumerate() {
            let in_section = section
                .as_ref()
                .filter(|section| section.segments.contains(&position));
            if events && in_section.is_none() {
                parse = Some(self.progress.state.alias_table.clone());
            }
            let cx = &cx.parsed_with(parse.as_ref().unwrap_or(cx.parse));
            if let Some(section) = in_section {
                if position == section.segments.start {
                    for list in &lists[section.lists.clone()] {
                        self.statement(script, list, None, edits, cx);
                    }
                    edits.replace_lines(section.lines.clone(), compinit::text(script, section));
                }
                index = section.lists.end;
                continue;
            }
            let unreachable = ended.then(|| self.progress.mark_after_end());
            let start = segment
                .as_ref()
                .map_or(index, |segment| segment.lists.start);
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
                            ended |= self.statement(script, list, None, edits, cx).1;
                        }
                        self.text_layer(script, bytes, line, &lists[range.clone()], edits, cx);
                    }
                    if definition(range.start) {
                        bodies.insert(range.start, cx.parse.clone());
                    } else if unreachable.is_none() {
                        self.alias_segment(script, whole, mark, events, edits, cx);
                    }
                }
                None => {
                    ended |= self.statement(script, &lists[index], None, edits, cx).1;
                    index += 1;
                }
            }
            if let Some(mark) = unreachable {
                self.progress.rewind_after_end(mark);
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
        let cx = &cx.at_line(script::start_line(list));
        if list.background {
            let text = lines.and_then(|lines| self.regenerated(script, list, lines, cx));
            return (text, false);
        }
        if list.sublist.next.is_some() || list.sublist.negated {
            return self.chain(script, list, lines, edits, cx);
        }
        if list.sublist.pipe.next.is_some() {
            self.forget(std::slice::from_ref(list));
            return (None, false);
        }
        self.command(script, &list.sublist.pipe.command, lines, edits, cx)
    }

    pub(super) fn command(
        &mut self,
        script: &Script,
        cmd: &Command,
        lines: Option<&RangeInclusive<usize>>,
        edits: &mut Edits,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        let last = lines.map_or(0, |lines| *lines.end());
        match cmd {
            Command::Simple(simple) => self.simple(simple, lines.is_some(), cx),
            Command::If(node) => self.branch(script, node, lines, edits, cx),
            Command::For(node) => self.for_loop(script, node, lines, edits, cx),
            Command::Group(body) => (
                None,
                self.lists(script, &body.lists, last, lines.is_some(), edits, cx),
            ),
            Command::Function(node) => {
                self.function(script, node, lines, edits, cx);
                (None, false)
            }
            other => {
                let list = List::of(other.clone());
                self.forget(std::slice::from_ref(&list));
                (None, false)
            }
        }
    }

    pub(super) fn forget(&mut self, lists: &[List]) {
        self.record_unfollowed(lists);
        self.alias_unfollowed(lists);
        for name in walk::assigned(lists) {
            self.progress.state.forget(&name);
        }
        self.sticky.emulation_changed |=
            walk::changes_emulation_in(lists, self.progress.state.in_function());
    }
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
