use std::ops::{Range, RangeInclusive};

use crate::syntax::{If, List, Logic, Program, same_structure};

use super::truth::Decide;
use super::{Compiler, Cx};
use crate::syntax::edits::Edits;
use crate::syntax::scan;
use crate::syntax::script::{self, Script, Segment};
use crate::syntax::walk;

impl Compiler {
    pub(super) fn chain(
        &mut self,
        script: &Script,
        list: &List,
        lines: Option<&RangeInclusive<usize>>,
        edits: &mut Edits,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        let sublist = &list.sublist;
        let simple_chain = sublist.pipe.next.is_none()
            && sublist.next.as_ref().is_some_and(|(_, rest)| {
                rest.next.is_none() && !rest.negated && rest.pipe.next.is_none()
            });
        let Some((operator, rest)) = sublist.next.as_ref().filter(|_| simple_chain) else {
            self.forget(std::slice::from_ref(list));
            return (None, false);
        };
        let truth = self
            .truth(&sublist.pipe.command, Decide::State)
            .map(|truth| truth != sublist.negated);
        let fixed = lines.filter(|_| {
            cx.eliminates()
                && self
                    .truth(&sublist.pipe.command, Decide::Commands)
                    .is_some()
        });
        let runs = match (operator, truth) {
            (Logic::And, Some(truth)) => Some(truth),
            (Logic::Or, Some(truth)) => Some(!truth),
            _ => None,
        };
        if truth.is_none() {
            self.forget(std::slice::from_ref(&List::of(
                sublist.pipe.command.clone(),
            )));
        }
        match runs {
            Some(true) => {
                let before = edits.len();
                let (replacement, ends) =
                    self.command(script, &rest.pipe.command, lines, edits, cx);
                if let (None, Some(lines)) = (&replacement, fixed) {
                    self.strip_test(script, list, lines, before, edits, cx);
                }
                (replacement, ends)
            }
            Some(false) => match fixed {
                Some(lines) => {
                    let dropped = List::of(rest.pipe.command.clone());
                    let returns = dropped_returns(std::slice::from_ref(&dropped), cx);
                    let range = script.byte_range(lines);
                    drop_code(script, range, None, returns, edits);
                    let status = if truth == Some(true) { ":\n" } else { "! :\n" };
                    (Some(status.to_string()), false)
                }
                None => (None, false),
            },
            None => {
                let saved = self.progress.state.clone();
                let ends = self.command(script, &rest.pipe.command, None, edits, cx).1;
                if ends {
                    self.progress.state = saved;
                } else {
                    self.progress.state.merge(&saved);
                }
                (None, false)
            }
        }
    }

    pub(super) fn branch(
        &mut self,
        script: &Script,
        node: &If,
        lines: Option<&RangeInclusive<usize>>,
        edits: &mut Edits,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        let last = lines.map_or(0, |lines| *lines.end());
        let owned = lines.is_some();
        let conds = std::iter::once(&node.cond).chain(node.elif.iter().map(|(cond, _)| cond));
        for cond in conds {
            self.forget(&cond.lists);
        }
        let saved = self.progress.state.clone();
        let mut arms: Vec<(Option<&Program>, &Program)> = vec![(Some(&node.cond), &node.then)];
        arms.extend(node.elif.iter().map(|(cond, body)| (Some(cond), body)));
        if let Some(body) = &node.else_ {
            arms.push((None, body));
        }
        let kept = lines
            .filter(|_| cx.eliminates())
            .and_then(|lines| self.kept_arm(script, &arms, *lines.end(), cx));
        let mut exits = Vec::new();
        let mut decided = false;
        for (cond, body) in &arms {
            self.progress.state = saved.clone();
            let taken = match cond {
                None => Some(true),
                Some(cond) => self.program_truth(cond, Decide::State),
            };
            if decided || taken == Some(false) {
                if kept.is_none() {
                    self.dead_arm(script, body, last, owned, edits, cx);
                }
                continue;
            }
            if !self.lists(script, &body.lists, last, owned, edits, cx) {
                exits.push(self.progress.state.clone());
            }
            decided |= taken == Some(true);
        }
        if !decided {
            exits.push(saved.clone());
        }
        let ends = match exits.split_first() {
            None => {
                self.progress.state = saved.clone();
                true
            }
            Some((first, rest)) => {
                let mut joined = first.clone();
                for state in rest {
                    joined.merge(state);
                }
                self.progress.state = joined;
                false
            }
        };
        let (Some(kept), Some(lines)) = (kept, lines) else {
            return (None, ends);
        };
        let text = kept.body.as_ref().map_or_else(String::new, |body| {
            edits.render_within(script, body.clone())
        });
        if script::parse(&text).is_err() {
            let after = std::mem::replace(&mut self.progress.state, saved.clone());
            for (index, (_, body)) in arms.iter().enumerate() {
                if kept.index != Some(index) {
                    self.progress.state = saved.clone();
                    self.dead_arm(script, body, last, owned, edits, cx);
                }
            }
            self.progress.state = after;
            return (None, ends);
        }
        let range = script.byte_range(lines);
        drop_code(script, range, kept.body.as_ref(), kept.returns, edits);
        (Some(text), ends)
    }

    fn dead_arm(
        &mut self,
        script: &Script,
        body: &Program,
        last: usize,
        owned: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let mark = self.progress.mark_dead_arm();
        self.lists(script, &body.lists, last, owned, edits, &cx.in_dead_arm());
        self.progress.rewind_dead_arm(mark);
    }

    fn kept_arm(
        &self,
        script: &Script,
        arms: &[(Option<&Program>, &Program)],
        last: usize,
        cx: &Cx,
    ) -> Option<Kept> {
        let mut index = None;
        for (position, (cond, _)) in arms.iter().enumerate() {
            if cond.map_or(Some(true), |cond| {
                self.program_truth(cond, Decide::Commands)
            })? {
                index = Some(position);
                break;
            }
        }
        let body = match index {
            None => None,
            Some(position) => {
                let lists = &arms[position].1.lists;
                let segments = script.segments(lists, last);
                let owned: Vec<&Segment> = segments.iter().flatten().collect();
                let (first, end) = (owned.first()?, owned.last()?);
                if owned.len() != segments.len() {
                    return None;
                }
                let range = script.byte_range(&(*first.lines.start()..=*end.lines.end()));
                if walk::reads_status(&lists[0]) {
                    return None;
                }
                Some(range)
            }
        };
        let returns = arms
            .iter()
            .enumerate()
            .flat_map(|(position, (cond, body))| {
                let body = (index != Some(position)).then_some(*body);
                cond.iter().copied().chain(body)
            })
            .map(|program| dropped_returns(&program.lists, cx))
            .sum();
        Some(Kept {
            index,
            body,
            returns,
        })
    }

    fn strip_test(
        &mut self,
        script: &Script,
        list: &List,
        lines: &RangeInclusive<usize>,
        before: usize,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let Some((_, rest)) = &list.sublist.next else {
            return;
        };
        let range = script.byte_range(lines);
        let text = &script.text[range.clone()];
        let command = List {
            sublist: (**rest).clone(),
            background: list.background,
            disown: list.disown,
        };
        let Some(split) = test_end(text, list, &command) else {
            return;
        };
        if walk::reads_status(&command) {
            return;
        }
        let start = range.start + split;
        if edits.len() == before {
            let line = *lines.start() + text[..split].matches('\n').count();
            let commands = std::slice::from_ref(&command);
            self.text_layer(script, start..range.end, line, commands, edits, cx);
        }
        edits.replace_bytes(range.start..start, String::new());
    }
}

struct Kept {
    index: Option<usize>,
    body: Option<Range<usize>>,
    returns: usize,
}

fn test_end(text: &str, list: &List, command: &List) -> Option<usize> {
    let mut test = list.clone();
    test.sublist.next = None;
    let reparses = |source: &str, expected: &List| {
        script::parse(source).is_ok_and(
            |program| matches!(program.lists.as_slice(), [only] if same_structure(only, expected)),
        )
    };
    let split = text
        .match_indices("&&")
        .chain(text.match_indices("||"))
        .map(|(at, _)| at + 2)
        .find(|&at| reparses(&text[..at - 2], &test) && reparses(&text[at..], command))?;
    let mut rest = &text[split..];
    loop {
        let trimmed = rest
            .trim_start_matches([' ', '\t', '\n'])
            .trim_start_matches("\\\n");
        if trimmed.len() == rest.len() {
            break;
        }
        rest = trimmed;
    }
    Some(text.len() - rest.len())
}

fn drop_code(
    script: &Script,
    range: Range<usize>,
    kept: Option<&Range<usize>>,
    returns: usize,
    edits: &mut Edits,
) {
    edits.returns_omitted += returns;
    for zero in scan::scan(&script.text[range.clone()]).zero_refs {
        let start = range.start + zero.range.start;
        if !kept.is_some_and(|kept| kept.contains(&start)) {
            edits.zero_done.push(start);
        }
    }
}

pub(super) fn dropped_returns(lists: &[List], cx: &Cx) -> usize {
    match cx.mode.file_scoped() {
        true => walk::file_returns(lists).unwrap_or_default(),
        false => 0,
    }
}
