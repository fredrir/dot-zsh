//! Loops: the passes the build follows, and where `break` and `continue` leave them.

use std::ops::RangeInclusive;

use crate::syntax::{For, List, Simple, Word};

use super::effects::unknown_parameters;
use super::ledger::Recorded;
use super::rules::Helper;
use super::{Compiler, Cx, rules};
use crate::diag::Unknowable;
use crate::eval::expand::{self, Var};
use crate::eval::state::State;
use crate::syntax::edits::Edits;
use crate::syntax::known::Known;
use crate::syntax::quote;
use crate::syntax::script::{self, Script};
use crate::syntax::walk;

impl Compiler {
    pub(super) fn for_loop(
        &mut self,
        script: &Script,
        node: &For,
        lines: Option<&RangeInclusive<usize>>,
        edits: &mut Edits,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        let touches = self.record_loop(node);
        if let Some(words) = walk::for_words(&node.list) {
            self.words_may_stop(words);
        }
        let values = walk::for_words(&node.list)
            .filter(|_| !node.select)
            .and_then(|words| {
                words
                    .iter()
                    .map(|word| self.loop_words(word))
                    .collect::<Option<Vec<_>>>()
            })
            .map(|values| values.concat());
        if lines.is_some()
            && let Some(text) = values
                .as_ref()
                .and_then(|values| self.unroll(node, values, cx))
        {
            return (Some(text), false);
        }
        let saved = self.progress.state.clone();
        self.apply(&touches);
        let body = cx.in_loop();
        let trial = Cx {
            analysis: true,
            ..body
        };
        let never = values.as_ref().is_some_and(Vec::is_empty);
        let counted = values.is_some();
        let (end, passes) = match values {
            Some(values) => {
                let (end, passes) = self.iterate_known_words(script, node, &values, &trial);
                (end, Some(passes))
            }
            None => {
                self.settle_loop(|this, edits| {
                    this.forget_vars(node);
                    this.pass(|this| this.lists(script, &node.body.lists, false, edits, &trial));
                });
                self.forget_vars(node);
                (saved, None)
            }
        };
        let effects = self.progress.effects();
        let began = self.progress.ledger.begin();
        let body = if never { body.in_dead_code() } else { body };
        let reported = self.progress.diagnostics.unknown_after();
        let exits = self
            .written(|this| this.lists(script, &node.body.lists, lines.is_some(), edits, &body));
        if never {
            self.progress.undo_effects(effects);
        }
        match counted {
            true => {
                self.progress.diagnostics.forget_unknown_after(reported);
                self.progress.state = end;
            }
            false => {
                self.join(&exits);
                self.progress.state.merge(&end);
                self.forget_vars(node);
            }
        }
        if let Some(passes) = passes.filter(|_| !never) {
            self.progress.ledger.record_instead(began, passes);
        }
        (None, false)
    }

    fn iterate_known_words(
        &mut self,
        script: &Script,
        node: &For,
        values: &[String],
        cx: &Cx,
    ) -> (State, Recorded) {
        let start = self.progress.state.clone();
        let mut head: Option<State> = None;
        let mut ends: Vec<State> = Vec::new();
        let mut reached = true;
        let reported = self.progress.diagnostics.unknown_after();
        let mark = self.progress.mark();
        let began = self.progress.ledger.begin();
        for chunk in values.chunks(node.vars.len().max(1)) {
            for (index, var) in node.vars.iter().enumerate() {
                let value = chunk.get(index).cloned().unwrap_or_default();
                self.progress.state.set(var.text(), Var::Scalar(value));
            }
            match &mut head {
                Some(head) => head.merge(&self.progress.state),
                None => head = Some(self.progress.state.clone()),
            }
            let (ended, exits) = self.in_loop(true, |this| {
                this.lists(script, &node.body.lists, false, &mut Edits::default(), cx)
            });
            ends.extend(exits.breaks);
            let next = (!ended).then(|| self.progress.state.clone());
            let Some(mut next) =
                next.into_iter()
                    .chain(exits.continues)
                    .reduce(|mut joined, state| {
                        joined.merge(&state);
                        joined
                    })
            else {
                reached = false;
                break;
            };
            std::mem::swap(&mut self.progress.state, &mut next);
        }
        if reached {
            ends.push(self.progress.state.clone());
        }
        let end = ends.into_iter().reduce(|mut joined, state| {
            joined.merge(&state);
            joined
        });
        let end = end.unwrap_or_else(|| self.progress.state.clone());
        let lost = self.progress.diagnostics.unknown_after_since(reported);
        let passes = self.progress.ledger.recorded_since(&began);
        self.progress.rewind(mark);
        for diagnostic in lost {
            self.progress.diagnostics.warn(diagnostic);
        }
        self.progress.state = head.unwrap_or(start);
        (end, passes)
    }

    // a function, a file or a block with an `always`: the build does not follow `break` and `continue` out of it
    pub(super) fn without_loop_control<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R {
        self.loops.push(Frame::Call);
        let result = run(self);
        self.loops.pop();
        result
    }

    fn in_loop<R>(&mut self, stops: bool, run: impl FnOnce(&mut Self) -> R) -> (R, Exits) {
        self.loops.push(Frame::Loop {
            exits: Exits::default(),
            stops,
        });
        let result = run(self);
        match self.loops.pop() {
            Some(Frame::Loop { exits, .. }) => (result, exits),
            _ => (result, Exits::default()),
        }
    }

    // one pass of a loop whose passes the build cannot count: it ends at the end of the body, or at a `break` or `continue`
    fn pass(&mut self, run: impl FnOnce(&mut Self) -> bool) {
        let (_, exits) = self.in_loop(true, run);
        self.join(&exits);
    }

    // the walk that writes a loop's body: all of it is written, and the states that leave it are kept
    fn written(&mut self, run: impl FnOnce(&mut Self) -> bool) -> Exits {
        self.in_loop(false, run).1
    }

    fn join(&mut self, exits: &Exits) {
        for state in exits.breaks.iter().chain(&exits.continues) {
            self.progress.state.merge(state);
        }
    }

    // `break` and `continue` out of `count` loops; whether the pass they are in ends there
    pub(super) fn leave_loops(&mut self, name: &str, count: Option<usize>) -> bool {
        let own = self
            .loops
            .iter()
            .rev()
            .take_while(|frame| matches!(frame, Frame::Loop { .. }))
            .count();
        let stops = matches!(self.loops.last(), Some(Frame::Loop { stops: true, .. }));
        if self.dead {
            return stops;
        }
        let outer = self.loops[..self.loops.len() - own]
            .iter()
            .any(|frame| matches!(frame, Frame::Loop { .. }));
        let count = match count {
            Some(count) if count <= own || !outer => count.min(own),
            _ if own == 0 && !outer => 0,
            _ => return self.leave_unknown(name),
        };
        let state = self.progress.state.clone();
        let at = self.loops.len().wrapping_sub(count);
        if let Some(Frame::Loop { exits, .. }) = self.loops.get_mut(at).filter(|_| count > 0) {
            match name == "break" {
                true => exits.breaks.push(state),
                false => exits.continues.push(state),
            }
        }
        stops
    }

    // loop control the build does not follow: out of a function, a file or an `always` block, or by a count it cannot read
    fn leave_unknown(&mut self, name: &str) -> bool {
        self.lose(name, Unknowable::AnyName);
        self.unknown_code();
        false
    }
}

// what `break` and `continue` meet on their way out: a loop, or code the build does not follow them out of
pub(super) enum Frame {
    Loop { exits: Exits, stops: bool },
    Call,
}

#[derive(Default)]
pub(super) struct Exits {
    breaks: Vec<State>,
    continues: Vec<State>,
}

impl Compiler {
    pub(super) fn while_loop(
        &mut self,
        script: &Script,
        cond: &[List],
        body: &[List],
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let inner = cx.in_loop();
        let trial = Cx {
            analysis: true,
            ..inner
        };
        self.settle_loop(|this, edits| {
            this.pass(|this| {
                this.lists(script, cond, false, edits, &trial);
                this.lists(script, body, false, edits, &trial)
            });
        });
        let head = self.progress.state.clone();
        self.lists(script, cond, false, edits, &inner);
        let exit = self.progress.state.clone();
        let exits = self.written(|this| this.lists(script, body, false, edits, &inner));
        self.progress.state = exit;
        self.progress.state.merge(&head);
        self.join(&exits);
    }

    // the helpers file the build writes is there when the shell runs
    fn loop_words(&self, word: &Word) -> Option<Vec<String>> {
        let state = &self.progress.state;
        let values = expand::words(word, state);
        let Some(helpers) = self
            .inputs
            .helpers()
            .filter(|helpers| !crate::exec::observe::exists(helpers))
        else {
            return values;
        };
        let bare = word.text().strip_suffix("(N)").unwrap_or(word.text());
        let options = glob::MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: true,
        };
        let matches = expand::pattern(&script::word(bare), state)
            .filter(|_| bare.contains(['*', '?', '[']))
            .is_some_and(|pattern| pattern.matches_path_with(helpers, options));
        let helpers = helpers.to_string_lossy().into_owned();
        match (values, matches) {
            (Some(mut values), true) if !values.contains(&helpers) => {
                values.push(helpers);
                values.sort();
                Some(values)
            }
            (None, true) => Some(vec![helpers]),
            (values, _) => values,
        }
    }

    fn forget_vars(&mut self, node: &For) {
        let state = &self.progress.state;
        let causes: Vec<String> = walk::for_words(&node.list)
            .into_iter()
            .flatten()
            .flat_map(|word| unknown_parameters(word, state))
            .collect();
        for var in &node.vars {
            self.progress.state.forget(var.text());
            self.progress.state.set_causes(var.text(), &causes);
        }
    }

    fn unroll(&mut self, node: &For, values: &[String], cx: &Cx) -> Option<String> {
        let [var] = node.vars.as_slice() else {
            return None;
        };
        let var = var.text();
        let body = &node.body.lists;
        if walk::contains_loop_control(body) {
            return None;
        }
        let simples: Vec<(&Simple, usize)> = body
            .iter()
            .map(|list| walk::sole_simple(list).map(|simple| (simple, list.line)))
            .collect::<Option<_>>()?;
        if !simples.iter().any(|(simple, _)| rules::folds(simple)) {
            return None;
        }
        let mark = self.progress.mark();
        let (text, exits) = self.in_loop(true, |this| this.unrolled(var, values, &simples, cx));
        // a `break` or `continue` a command reached needs the loop
        if text.is_none() || !exits.breaks.is_empty() || !exits.continues.is_empty() {
            self.progress.rewind(mark);
            return None;
        }
        text
    }

    // whether the command runs no code but files it reads with `source`: the
    // builtin, not a function of its name, or a helper the build recognizes
    fn sources(&self, simple: &Simple) -> bool {
        let words = walk::words(simple);
        let Some(name) = walk::invoked(&words).first() else {
            return false;
        };
        if let Some(helper) = Helper::parse(name) {
            return helper.folds() && self.helper_matches(helper);
        }
        let function = self.callable(name).is_some() || self.progress.state.opaque(name, true);
        walk::named(name) == Some(Known::Source) && !function
    }

    fn unrolled(
        &mut self,
        var: &str,
        values: &[String],
        simples: &[(&Simple, usize)],
        cx: &Cx,
    ) -> Option<String> {
        let mut text = String::new();
        let mut units = self.progress.ledger.units.len();
        for value in values {
            self.progress.state.set(var, Var::Scalar(value.clone()));
            text.push_str(&format!("{var}={}\n", quote::word(value)));
            for (simple, line) in simples {
                units = self.statement_begins(units, simple);
                let cx = &cx.at_line(*line);
                let file = self.sources(simple);
                let (replacement, ends) = self.simple(simple, true, cx);
                // code the build did not read may hold a `break` or `continue`;
                // a file does not: zsh takes one there as outside every loop
                if !(simple.words.is_empty() || file || self.progress.state.knows()) {
                    return None;
                }
                let piece = match (ends, replacement) {
                    (false, Some(piece)) => piece,
                    (false, None) => self.alias_piece(script::reprint(simple)?, cx),
                    (true, _) => return None,
                };
                text.push_str(&piece);
                if !piece.ends_with('\n') {
                    text.push('\n');
                }
            }
        }
        Some(text)
    }
}
