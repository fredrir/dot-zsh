//! A `return` the text of a file does not show: a command word that is
//! `return` only once zsh expands it, a word or an `eval` the build cannot
//! compute, an `eval` of text that returns. In a sourced file it ends that
//! file. Compiled into the bundle it would end the bundle, and there is no
//! word to rewrite, so the file that holds one stays a `source`.

use crate::syntax::{Flow, Part, Simple, Word};

use super::{Compiler, Cx, Mode};
use crate::diag::Declined;
use crate::eval::expand;
use crate::syntax::known::Known;
use crate::syntax::lexer;
use crate::syntax::script::Script;
use crate::syntax::walk;

#[derive(Default)]
pub(super) struct Hidden {
    found: Option<Declined>,
    last: Option<Declined>,
}

impl Hidden {
    pub(super) fn enter(&mut self) -> Option<Declined> {
        self.found.take()
    }

    /// What the script just walked may return by, also kept for the `eval` that ran it.
    pub(super) fn leave(&mut self, outer: Option<Declined>) -> Option<Declined> {
        let found = std::mem::replace(&mut self.found, outer);
        self.last = found.as_ref().map(again);
        found
    }
}

impl Compiler {
    /// Notes that the code at this place may return from the file it stands in.
    pub(super) fn may_return(&mut self, reason: Declined, cx: &Cx) {
        let in_function = cx.mode == Mode::Function || self.progress.state.in_function();
        if !in_function && !self.dead {
            self.returns.found.get_or_insert(reason);
        }
    }

    pub(super) fn command_may_return(&mut self, simple: &Simple, cx: &Cx) {
        if let Some(reason) = self.hidden_return(simple) {
            self.may_return(reason, cx);
        }
    }

    /// An `eval` runs its text where it stands: what the text returns from is
    /// this file. `script` is the text when the build knows it and has just
    /// followed it.
    pub(super) fn eval_may_return(&mut self, script: Option<&Script>, cx: &Cx) {
        let followed = self.returns.last.take();
        let reason = match script.map(|script| walk::file_returns(&script.program.lists)) {
            None => Some(Declined::MayReturn),
            Some(Some(0)) => followed,
            Some(_) => Some(Declined::TopLevelReturn),
        };
        if let Some(reason) = reason {
            self.may_return(reason, cx);
        }
    }

    /// A statement that uses an alias runs the text the alias leaves, which
    /// is `script` when the build can parse it.
    pub(super) fn alias_may_return(&mut self, script: Option<&Script>, cx: &Cx) {
        match script.map(|script| walk::file_returns(&script.program.lists)) {
            None => self.may_return(Declined::MayReturn, cx),
            Some(Some(0)) => {}
            Some(_) => self.may_return(Declined::TopLevelReturn, cx),
        }
    }

    /// A statement left for zsh to parse runs what its aliases leave.
    pub(super) fn aliases_may_return(&mut self, text: &str, cx: &Cx) {
        let words = lexer::words(text).unwrap_or_default();
        let mut plain = words.iter().filter(|word| word.plain);
        if plain.any(|word| cx.parse.may_return(&text[word.range.clone()])) {
            self.may_return(Declined::MayReturn, cx);
        }
    }

    pub(super) fn eval_begins(&mut self) {
        self.returns.last = None;
    }

    fn hidden_return(&self, simple: &Simple) -> Option<Declined> {
        let state = &self.progress.state;
        let modifies =
            |word: &&Word| expand::arg(word, state).is_some_and(|name| walk::modifies(&name));
        let word = simple.words.iter().find(|word| !modifies(word))?;
        let stated = simple.control.as_ref().map(|control| control.flow) == Some(Flow::Return);
        match expand::arg(word, state) {
            Some(name) if name.is_empty() => Some(Declined::MayReturn),
            Some(name) if Known::parse(&name) == Some(Known::Return) => {
                (!stated).then_some(Declined::TopLevelReturn)
            }
            Some(_) => None,
            None if stated => None,
            None => spells_return(word).then_some(Declined::MayReturn),
        }
    }
}

fn again(reason: &Declined) -> Declined {
    match reason {
        Declined::TopLevelReturn => Declined::TopLevelReturn,
        _ => Declined::MayReturn,
    }
}

const EXPANDS: [char; 12] = ['$', '`', '*', '?', '[', '\\', '\'', '"', '~', '=', '{', '<'];

// Whether a word the build cannot expand may come out as `return`: text zsh
// takes as written is that text, and text around an expansion has to be made
// of the letters.
fn spells_return(word: &Word) -> bool {
    fn fits(text: &str) -> bool {
        text.chars().all(|letter| "return".contains(letter))
    }
    fn written(parts: &[Part]) -> Option<String> {
        parts
            .iter()
            .map(|part| match part {
                Part::Text { text, .. } if !text.contains(EXPANDS) => Some(text.clone()),
                Part::Quoted(text) => Some(text.clone()),
                Part::Double(inner) => written(inner),
                Part::Text { .. } | Part::Param(_) | Part::Unknown => None,
            })
            .collect()
    }
    fn around(parts: &[Part]) -> bool {
        parts.iter().all(|part| match part {
            Part::Text { text, .. } => fits(&text.replace(EXPANDS, "")),
            Part::Quoted(text) => fits(text),
            Part::Double(inner) => around(inner),
            Part::Param(_) | Part::Unknown => true,
        })
    }
    match word.parts() {
        Some(parts) => match written(&parts.list) {
            Some(text) => text == "return",
            None => around(&parts.list),
        },
        None if word.text().contains(EXPANDS) => fits(
            &word
                .text()
                .replace(|letter: char| !letter.is_alphanumeric(), ""),
        ),
        None => word.text() == "return",
    }
}
