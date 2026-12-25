use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use crate::syntax::{Command, List, Pipe};

use super::branches::dropped_returns;
use super::{Compiler, Cx};
use crate::eval::alias;
use crate::integrations::compinit;
use crate::syntax::edits::Edits;
use crate::syntax::script::{Script, Segment};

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
                let (_, names) = self.collect_unit(cx, |this, cx| {
                    this.file_lists(script, inside, events, edits, cx)
                });
                self.wrap_window(script, &window, edits, origin, names);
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
            compinit::find(lists, &segments)
        };
        let single = Self::single_calls(script, lists, &segments, section.as_ref(), cx);
        let definition = |index: usize| single.iter().any(|(definition, ..)| *definition == index);
        let mut ended = false;
        let mut index = 0;
        let mut bodies: BTreeMap<usize, alias::Table> = BTreeMap::new();
        let mut parse = None;
        let mut units = self.progress.ledger.units.len();
        for (position, segment) in segments.into_iter().enumerate() {
            let first = segment
                .as_ref()
                .map_or(index, |segment| segment.lists.start);
            self.status_read(units, lists.get(first));
            units = self.progress.ledger.units.len();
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
            let unreached = ended.then(|| self.progress.effects());
            let dead = cx.in_dead_code();
            let cx = if unreached.is_some() { &dead } else { cx };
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
        let cx = &cx.at_line(list.line);
        let place = std::mem::replace(&mut self.place, cx.location());
        let dead = self.dead;
        self.dead |= cx.scope.dead;
        let watch = self.watch(list);
        let result = self.watched(script, list, lines, edits, cx);
        self.noticed(watch);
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
            self.record_reads(std::slice::from_ref(&List {
                background: false,
                ..list.clone()
            }));
            let text = lines.and_then(|lines| self.regenerated(script, list, lines, cx));
            return (text, false);
        }
        if list.sublist.next.is_some() || list.sublist.negated {
            return self.chain(script, list, lines, edits, cx);
        }
        let stage = self.last_stage(&list.sublist.pipe);
        if list.sublist.coproc {
            self.record_test(&stage.command);
            return (None, false);
        }
        if list.sublist.pipe.next.is_some() {
            return self.command(script, &stage.command, None, edits, cx);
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
                let ends = self.lists(script, &node.body.lists, false, edits, cx);
                (
                    None,
                    self.lists(script, &node.always.lists, false, edits, cx) || ends,
                )
            }
            Command::Redirected(inner, _) => {
                self.forget_node(cmd);
                self.command(script, inner, None, edits, cx)
            }
            other => {
                let list = List::of(other.clone());
                self.forget(std::slice::from_ref(&list));
                (None, false)
            }
        }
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
