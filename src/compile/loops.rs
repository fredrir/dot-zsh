use std::ops::RangeInclusive;

use crate::syntax::{For, Simple};

use super::{Compiler, Cx, rules};
use crate::eval::expand::{self, Mode as Expand, Var};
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
        self.record_loop(node);
        if lines.is_some() && !node.select {
            let values = walk::for_words(&node.list).and_then(|words| {
                words
                    .iter()
                    .map(|word| expand::words(word, &self.progress.state, Expand::Args))
                    .collect::<Option<Vec<_>>>()
            });
            if let Some(text) = values.and_then(|values| self.unroll(node, &values.concat(), cx)) {
                return (Some(text), false);
            }
        }
        let saved = self.progress.state.clone();
        self.forget_vars(node);
        let body = cx.in_loop();
        self.lists(script, &node.body.lists, lines.is_some(), edits, &body);
        self.progress.state.merge(&saved);
        self.forget_vars(node);
        (None, false)
    }

    fn forget_vars(&mut self, node: &For) {
        for var in &node.vars {
            self.progress.state.forget(var.text());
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
        let simples: Vec<&Simple> = body.iter().map(walk::sole_simple).collect::<Option<_>>()?;
        if !simples.iter().any(|simple| rules::folds(simple)) {
            return None;
        }
        let mark = self.progress.mark();
        let mut text = String::new();
        for value in values {
            self.progress.state.set(var, Var::Scalar(value.clone()));
            text.push_str(&format!("{var}={}\n", quote::word(value)));
            for simple in &simples {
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
