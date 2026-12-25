use std::ops::{Range, RangeInclusive};

use crate::syntax::{ArmEnd, Case, Command, If, List, Logic, Program, Sublist};

use super::truth::{self, Decide};
use super::{Compiler, Cx};
use crate::eval::state::State;
use crate::syntax::edits::Edits;
use crate::syntax::scan::{self, ZeroForm};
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
        let from = lines.map_or(list.span.start, |lines| script.byte_range(lines).start);
        self.chain_from(script, list, lines, from, edits, cx)
    }

    // `from` is where the text of this chain starts once the tests before it are cut
    fn chain_from(
        &mut self,
        script: &Script,
        list: &List,
        lines: Option<&RangeInclusive<usize>>,
        from: usize,
        edits: &mut Edits,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        let sublist = &list.sublist;
        let simple_chain = sublist.pipe.next.is_none()
            && sublist.next.as_ref().is_some_and(|(_, rest)| {
                rest.next.is_none() && !rest.negated && rest.pipe.next.is_none()
            });
        let Some((operator, rest)) = sublist.next.as_ref().filter(|_| simple_chain) else {
            self.probe_modules(std::slice::from_ref(list));
            let led = lines.and_then(|lines| self.led_chain(script, list, lines, from, edits, cx));
            return led
                .unwrap_or_else(|| (None, self.follow_chain(script, list, lines, edits, cx)));
        };
        self.probe_modules(std::slice::from_ref(list));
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
        let gone = fixed
            .is_some_and(|lines| runs == Some(false) || chained(script, list, lines).is_some());
        let before = edits.len();
        match truth {
            Some(_) if gone => {}
            Some(_) => self.record_test(&sublist.pipe.command),
            None => {
                let owned = leads(list, lines);
                self.lead(script, &sublist.pipe.command, owned, edits, cx);
            }
        }
        let led = lines.filter(|_| edits.len() != before);
        match runs {
            Some(true) => {
                let before = edits.len();
                let (replacement, ends) =
                    self.command(script, &rest.pipe.command, lines, edits, cx);
                if let (None, Some(lines)) = (&replacement, fixed) {
                    self.strip_test(script, list, lines, from..before, edits, cx);
                }
                let head = script.text.get(from..rest.start);
                let replacement = match (replacement, head) {
                    (Some(text), Some(head)) if truth::acts(&sublist.pipe.command) => {
                        Some(format!("{head}{{\n{text}}}\n"))
                    }
                    (replacement, _) => replacement,
                };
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
                let cx = &cx.on_some_paths();
                let opened = self.open_barrier(script, list, Some((*operator, rest.start)), cx);
                let ends = self.command(script, &rest.pipe.command, None, edits, cx).1;
                let drain = self.close_barrier(opened);
                self.rejoin(drain);
                if ends {
                    self.progress.state = saved;
                } else {
                    self.progress.state.merge(&saved);
                }
                if let Some(lines) = led {
                    self.rest_layer(script, list, lines, edits, cx);
                }
                (None, false)
            }
        }
    }

    // The command in front of a chain runs once, where the chain stands: the
    // lines of an anonymous function there are compiled like those of one that
    // stands alone.
    fn lead(
        &mut self,
        script: &Script,
        command: &Command,
        owned: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) -> bool {
        match command {
            Command::Function(node) if owned && node.is_anonymous() => {
                self.anonymous(script, node, true, edits, cx);
                false
            }
            _ => self.command(script, command, None, edits, cx).1,
        }
    }

    // what follows a command whose own lines were rewritten has no other text layer
    fn rest_layer(
        &mut self,
        script: &Script,
        list: &List,
        lines: &RangeInclusive<usize>,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let Some(command) = following(script, list, lines) else {
            return;
        };
        let range = command.span.start..script.byte_range(lines).end;
        let commands = std::slice::from_ref(&command);
        self.text_layer(script, range, command.line, commands, edits, cx);
    }

    // Three or more commands behind a first test the build fixes. When the test
    // lets the next command run, the chain is what follows the test. When it
    // does not and every later command hangs on the same answer, none of it runs.
    fn led_chain(
        &mut self,
        script: &Script,
        list: &List,
        lines: &RangeInclusive<usize>,
        from: usize,
        edits: &mut Edits,
        cx: &Cx,
    ) -> Option<(Option<String>, bool)> {
        let sublist = &list.sublist;
        let (operator, rest) = sublist.next.as_ref().filter(|_| cx.eliminates())?;
        let truth = self.pipe_truth(sublist, Decide::Commands)?;
        if truth != (*operator == Logic::And) {
            let hangs = std::iter::successors(rest.next.as_ref(), |(_, next)| next.next.as_ref())
                .all(|(later, _)| later == operator);
            let dropped = tail(list, rest, list.line);
            let returns = dropped_returns(std::slice::from_ref(&dropped), cx);
            return hangs.then(|| {
                drop_code(script, script.byte_range(lines), None, returns, edits);
                let status = if truth { ":\n" } else { "! :\n" };
                (Some(status.to_string()), false)
            });
        }
        let command = chained(script, list, lines)?;
        let before = edits.len();
        let start = command.span.start;
        let (replacement, ends) = self.chain_from(script, &command, Some(lines), start, edits, cx);
        if replacement.is_none() {
            self.strip_test(script, list, lines, from..before, edits, cx);
        }
        Some((replacement, ends))
    }

    fn follow_chain(
        &mut self,
        script: &Script,
        list: &List,
        lines: Option<&RangeInclusive<usize>>,
        edits: &mut Edits,
        cx: &Cx,
    ) -> bool {
        let first = &list.sublist;
        let saved = self.progress.state.clone();
        let mut paths: Vec<(State, Option<bool>)> = Vec::new();
        let before = edits.len();
        if let Step::Exits(status) = self.chain_step(script, first, leads(list, lines), edits, cx) {
            paths.push((self.progress.state.clone(), status));
        }
        let led = lines.filter(|_| edits.len() != before);
        let mut node = first;
        let unsure = cx.on_some_paths();
        while let Some((operator, next)) = &node.next {
            node = next;
            let mut taken = Vec::new();
            let runs =
                |status: Option<bool>| status.map(|status| status == (*operator == Logic::And));
            let skips = paths.iter().any(|(_, status)| runs(*status) != Some(true));
            let cx = if skips { &unsure } else { cx };
            for (state, status) in paths {
                let runs = runs(status);
                if runs != Some(true) {
                    let skipped = status.or(Some(*operator == Logic::Or));
                    taken.push((state.clone(), skipped));
                }
                if runs != Some(false) {
                    self.progress.state = state;
                    let link = Some((*operator, next.start));
                    let opened = self.open_barrier(script, list, link, cx);
                    let step = self.chain_step(script, next, false, edits, cx);
                    let drain = self.close_barrier(opened);
                    self.rejoin(drain);
                    if let Step::Exits(status) = step {
                        taken.push((self.progress.state.clone(), status));
                    }
                }
            }
            paths = join_by_status(taken);
        }
        let Some((first, rest)) = paths.split_first() else {
            self.progress.state = saved;
            return true;
        };
        let mut state = first.0.clone();
        for (other, _) in rest {
            state.merge(other);
        }
        self.progress.state = state;
        if let Some(lines) = led {
            self.rest_layer(script, list, lines, edits, cx);
        }
        false
    }

    fn chain_step(
        &mut self,
        script: &Script,
        node: &Sublist,
        owned: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) -> Step {
        if let Some(truth) = self.pipe_truth(node, Decide::State) {
            self.record_test(&node.pipe.command);
            return Step::Exits(Some(truth));
        }
        let stage = self.last_stage(&node.pipe);
        if node.coproc {
            self.record_test(&stage.command);
            return Step::Exits(None);
        }
        let piped = cx.redirected();
        let cx = if node.pipe.next.is_some() { &piped } else { cx };
        match self.lead(script, &stage.command, owned, edits, cx) {
            true => Step::EndsShell,
            false => Step::Exits(None),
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
        let owned = lines.is_some();
        let saved = self.progress.state.clone();
        let mut arms: Vec<(Option<&Program>, &Program)> = vec![(Some(&node.cond), &node.then)];
        arms.extend(node.elif.iter().map(|(cond, body)| (Some(cond), body)));
        if let Some(body) = &node.else_ {
            arms.push((None, body));
        }
        for (cond, _) in &arms {
            if let Some(cond) = cond {
                self.probe_modules(&cond.lists);
            }
        }
        let kept = (owned && cx.eliminates())
            .then(|| self.kept_arm(script, &arms, cx))
            .flatten();
        let mut exits = Vec::new();
        let mut decided = false;
        let mut tested = saved.clone();
        let mut unsure = false;
        let some_paths = cx.on_some_paths();
        for (cond, body) in &arms {
            self.progress.state = tested.clone();
            let taken = match cond {
                None => Some(true),
                Some(cond) => self.program_truth(cond, Decide::State),
            };
            let reached = if unsure { &some_paths } else { cx };
            unsure |= taken.is_none();
            let within = if unsure { &some_paths } else { cx };
            if let Some(cond) = cond.filter(|_| !decided && taken.is_some() && kept.is_none()) {
                self.record_reads(&cond.lists);
            }
            if decided || taken == Some(false) {
                if kept.is_none() {
                    self.dead_arm(script, body, owned, edits, cx);
                }
                continue;
            }
            if let Some(cond) = cond.filter(|_| taken.is_none()) {
                self.lists(script, &cond.lists, false, edits, reached);
                tested = self.progress.state.clone();
            }
            if !self.lists(script, &body.lists, owned, edits, within) {
                exits.push(self.progress.state.clone());
            }
            decided |= taken == Some(true);
        }
        if !decided {
            exits.push(tested);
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
                    self.dead_arm(script, body, owned, edits, cx);
                }
            }
            self.progress.state = after;
            return (None, ends);
        }
        let range = script.byte_range(lines);
        drop_code(script, range, kept.body.as_ref(), kept.returns, edits);
        (Some(text), ends)
    }

    pub(super) fn case(&mut self, script: &Script, node: &Case, edits: &mut Edits, cx: &Cx) {
        let start = self.progress.state.clone();
        let mut exits = vec![start.clone()];
        let mut carried: Option<State> = None;
        for arm in &node.arms {
            let mut entry = start.clone();
            if let Some(carried) = &carried {
                entry.merge(carried);
            }
            self.progress.state = entry;
            if self.lists(script, &arm.body.lists, false, edits, &cx.on_some_paths()) {
                continue;
            }
            let end = self.progress.state.clone();
            match arm.end {
                ArmEnd::Break => exits.push(end),
                ArmEnd::FallThrough | ArmEnd::TestNext => match &mut carried {
                    Some(carried) => carried.merge(&end),
                    None => carried = Some(end),
                },
            }
        }
        exits.extend(carried);
        let mut joined = start;
        for exit in &exits {
            joined.merge(exit);
        }
        self.progress.state = joined;
    }

    fn dead_arm(
        &mut self,
        script: &Script,
        body: &Program,
        owned: bool,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let effects = self.progress.effects();
        self.lists(script, &body.lists, owned, edits, &cx.in_dead_code());
        self.progress.undo_effects(effects);
    }

    fn kept_arm(
        &self,
        script: &Script,
        arms: &[(Option<&Program>, &Program)],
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
                let segments = script.segments(lists);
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

    // `cut` is where the test's text starts and how many edits there were before its command
    fn strip_test(
        &mut self,
        script: &Script,
        list: &List,
        lines: &RangeInclusive<usize>,
        cut: Range<usize>,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let Some(command) = chained(script, list, lines) else {
            return;
        };
        let range = script.byte_range(lines);
        let start = command.span.start;
        if edits.len() == cut.end {
            let commands = std::slice::from_ref(&command);
            self.text_layer(script, start..range.end, command.line, commands, edits, cx);
        }
        edits.replace_bytes(cut.start..start, String::new());
    }
}

// the commands a test guards, when the test can be cut from in front of them
// Whether the command in front of this chain may have its lines rewritten. A
// name asked of the prompt is rewritten for the statement as a whole.
fn leads(list: &List, lines: Option<&RangeInclusive<usize>>) -> bool {
    let sublist = &list.sublist;
    let alone = sublist.next.is_some() && !sublist.coproc && sublist.pipe.next.is_none();
    let asks_prompt = || {
        let refs = scan::within(std::slice::from_ref(list), 0).zero_refs;
        refs.iter().any(|zero| zero.form != ZeroForm::Name)
    };
    lines.is_some() && alone && !asks_prompt()
}

fn chained(script: &Script, list: &List, lines: &RangeInclusive<usize>) -> Option<List> {
    following(script, list, lines).filter(|command| !walk::reads_status(command))
}

fn following(script: &Script, list: &List, lines: &RangeInclusive<usize>) -> Option<List> {
    let (_, rest) = list.sublist.next.as_ref()?;
    let range = script.byte_range(lines);
    let text = &script.text[range.clone()];
    let split = rest
        .start
        .checked_sub(range.start)
        .filter(|split| *split <= text.len())?;
    let line = *lines.start() + text[..split].matches('\n').count();
    Some(tail(list, rest, line))
}

fn tail(list: &List, rest: &Sublist, line: usize) -> List {
    List {
        sublist: rest.clone(),
        background: list.background,
        disown: list.disown,
        span: rest.start..list.span.end,
        line,
    }
}

struct Kept {
    index: Option<usize>,
    body: Option<Range<usize>>,
    returns: usize,
}

enum Step {
    EndsShell,
    Exits(Option<bool>),
}

fn join_by_status(paths: Vec<(State, Option<bool>)>) -> Vec<(State, Option<bool>)> {
    let mut out: Vec<(State, Option<bool>)> = Vec::new();
    for (state, status) in paths {
        match out.iter_mut().find(|(_, known)| *known == status) {
            Some((joined, _)) => joined.merge(&state),
            None => out.push((state, status)),
        }
    }
    out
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
