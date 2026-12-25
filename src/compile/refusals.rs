//! A word zsh refuses to expand: a pattern that names no file or is badly
//! formed, a `~name` or `=name` that names nothing. The error ends the
//! statement, every function being run and the file being read, and startup
//! goes on after the `source` of that file. The build does not know the
//! files the shell will start among, so a word it could not expand itself
//! may be refused: what runs after the file starts from that place as well
//! as from the file's end.

use crate::syntax::{Simple, Value, Word};

use super::Compiler;
use crate::eval::expand::{self, Env as _};
use crate::eval::options::Opt;
use crate::eval::state::State;
use crate::syntax::known::Known;
use crate::syntax::{lexer, script, walk};

impl Compiler {
    pub(super) fn command_may_stop(&mut self, simple: &Simple) {
        let state = &self.progress.state;
        let modifiers: Vec<String> = simple
            .words
            .iter()
            .map_while(|word| expand::arg(word, state).filter(|value| walk::modifies(value)))
            .collect();
        if modifiers.iter().any(|modifier| modifier == "noglob") {
            return;
        }
        let declares = simple
            .words
            .first()
            .and_then(|word| Known::parse(word.text()))
            .is_some_and(Known::declares);
        let assigned = state.option(Opt::GlobAssign) != Some(false);
        let values = simple
            .assigns
            .iter()
            .flat_map(|assign| match &assign.value {
                Value::Array(words) => words.iter().collect(),
                Value::Scalar(word) if assigned => vec![word],
                Value::Scalar(_) => Vec::new(),
            });
        let targets = simple.redirects.iter().map(|redirect| &redirect.target);
        let refused = values
            .chain(targets)
            .any(|word| expand::may_refuse(word, state))
            || simple.words.iter().any(|word| match declares {
                true => declared_may_refuse(word, state),
                false => expand::may_refuse(word, state),
            });
        if refused {
            self.may_stop();
        }
    }

    pub(super) fn words_may_stop(&mut self, words: &[Word]) {
        let state = &self.progress.state;
        if words.iter().any(|word| expand::may_refuse(word, state)) {
            self.may_stop();
        }
    }

    fn may_stop(&mut self) {
        if !self.dead {
            self.leaves();
            self.stops = true;
        }
    }

    /// Starts a function call; `called` ends it.
    pub(super) fn calling(&mut self) -> bool {
        std::mem::take(&mut self.stops)
    }

    /// An error in a function ends its caller as well, so a word the
    /// function may refuse is a place the caller may be left at.
    pub(super) fn called(&mut self, before: bool) {
        if std::mem::replace(&mut self.stops, before) {
            self.may_stop();
        }
    }

    /// Runs a script. `source` is where an error stops: the caller goes on
    /// after it, unless the script is the text of an `eval`.
    pub(super) fn sourcing<R>(&mut self, eval: bool, run: impl FnOnce(&mut Self) -> R) -> R {
        let before = std::mem::take(&mut self.stops);
        let result = run(self);
        self.stops = before || (eval && self.stops);
        result
    }
}

// A declaration takes `name=value` as written. Of `name=(...)` zsh globs
// the elements, but not `[key]=value` ones.
fn declared_may_refuse(word: &Word, state: &State) -> bool {
    let Some((_, value)) = word.text().split_once('=') else {
        return expand::may_refuse(word, state);
    };
    let elements = value
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .filter(|elements| !elements.contains("]="));
    let Some(elements) = elements else {
        return false;
    };
    lexer::words(elements).is_none_or(|words| {
        words
            .iter()
            .any(|word| expand::may_refuse(&script::word(&elements[word.range.clone()]), state))
    })
}
