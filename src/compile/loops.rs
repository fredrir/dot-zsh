use std::ops::RangeInclusive;

use crate::syntax::{For, List, Simple, Word};

use super::effects::unknown_parameters;
use super::ledger::Recorded;
use super::{Compiler, Cx, rules};
use crate::eval::expand::{self, Var};
use crate::eval::state::State;
use crate::syntax::edits::Edits;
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
        let end = match values {
            Some(values) => Some(self.iterate_known_words(script, node, &values, &trial)),
            None => {
                self.settle_loop(|this, edits| {
                    this.forget_vars(node);
                    this.without_loop_control(|this| {
                        this.lists(script, &node.body.lists, false, edits, &trial)
                    });
                });
                self.forget_vars(node);
                None
            }
        };
        let effects = self.progress.effects();
        let began = self.progress.ledger.begin();
        let body = if never { body.in_dead_code() } else { body };
        self.without_loop_control(|this| {
            this.lists(script, &node.body.lists, lines.is_some(), edits, &body)
        });
        if never {
            self.progress.undo_effects(effects);
        }
        match end {
            Some((end, passes)) => {
                self.progress.state = end;
                if !never {
                    self.progress.ledger.record_instead(began, passes);
                }
            }
            None => {
                self.progress.state.merge(&saved);
                self.forget_vars(node);
            }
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
            self.loops.push(Some(Exits::default()));
            let ended = self.lists(script, &node.body.lists, false, &mut Edits::default(), cx);
            let exits = self.loops.pop().flatten().unwrap_or_default();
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

    pub(super) fn without_loop_control<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R {
        self.loops.push(None);
        let result = run(self);
        self.loops.pop();
        result
    }

    pub(super) fn leave_iterated_pass(&mut self, breaks: bool) -> bool {
        let state = self.progress.state.clone();
        let Some(Some(exits)) = self.loops.last_mut() else {
            return false;
        };
        if self.dead {
            return true;
        }
        match breaks {
            true => exits.breaks.push(state),
            false => exits.continues.push(state),
        }
        true
    }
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
            this.without_loop_control(|this| {
                this.lists(script, cond, false, edits, &trial);
                this.lists(script, body, false, edits, &trial)
            });
        });
        let head = self.progress.state.clone();
        self.lists(script, cond, false, edits, &inner);
        let exit = self.progress.state.clone();
        self.without_loop_control(|this| this.lists(script, body, false, edits, &inner));
        self.progress.state = exit;
        self.progress.state.merge(&head);
    }

    // the helpers file the build writes is there when the shell runs
    fn loop_words(&self, word: &Word) -> Option<Vec<String>> {
        let state = &self.progress.state;
        let values = expand::words(word, state);
        let Some(helpers) = self.inputs.helpers().filter(|helpers| !helpers.exists()) else {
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
        let mut text = String::new();
        for value in values {
            self.progress.state.set(var, Var::Scalar(value.clone()));
            text.push_str(&format!("{var}={}\n", quote::word(value)));
            for (simple, line) in &simples {
                let cx = &cx.at_line(*line);
                let (replacement, ends) = self.simple(simple, true, cx);
                let piece = match (ends, replacement) {
                    (false, Some(piece)) => Some(piece),
                    (false, None) => script::reprint(simple).map(|text| self.alias_piece(text, cx)),
                    (true, _) => None,
                };
                let Some(piece) = piece else {
                    self.progress.rewind(mark);
                    return None;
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
