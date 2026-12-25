//! A word zsh refuses to expand: a pattern that names no file or is badly
//! formed, a `~name` or `=name` that names nothing. The error ends the
//! statement, every function being run and the file being read, and startup
//! goes on after the `source` of that file. The build does not know the
//! files the shell will start among, so a word it could not expand itself
//! may be refused: what runs after the file starts from that place as well
//! as from the file's end.

use crate::syntax::{Assign, List, Simple, Value, Word};

use super::Compiler;
use crate::eval::expand::{self, Env as _};
use crate::eval::options::Opt;
use crate::eval::state::State;
use crate::syntax::known::Known;
use crate::syntax::{lexer, script, walk};

impl Compiler {
    /// The words of a command and the targets it redirects to. `noglob`
    /// keeps zsh from matching patterns, not from looking names up.
    pub(super) fn command_may_stop(&mut self, simple: &Simple) -> bool {
        let state = &self.progress.state;
        let modifiers: Vec<String> = simple
            .words
            .iter()
            .map_while(|word| expand::arg(word, state).filter(|value| walk::modifies(value)))
            .collect();
        let matched = !modifiers.iter().any(|modifier| modifier == "noglob");
        let declares = simple
            .words
            .first()
            .and_then(|word| Known::parse(word.text()))
            .is_some_and(Known::declares);
        let refused = simple.words.iter().any(|word| {
            computes(word.text())
                || match (matched, declares) {
                    (false, _) => expand::may_refuse_name(word, state, false),
                    (true, true) => declared_may_refuse(word, state),
                    (true, false) => expand::may_refuse(word, state),
                }
        });
        let targets: Vec<&Word> = simple.redirects.iter().map(|to| &to.target).collect();
        if refused {
            self.may_stop();
        }
        self.targets_may_stop(&targets);
        refused
    }

    /// The value of an assignment, which zsh expands when the assignments
    /// in front of it are made.
    pub(super) fn assignment_may_stop(&mut self, assign: &Assign) {
        let state = &self.progress.state;
        let matched = state.option(Opt::GlobAssign) != Some(false);
        let refused = match &assign.value {
            Value::Array(words) => words
                .iter()
                .any(|word| computes(word.text()) || expand::may_refuse(word, state)),
            Value::Scalar(word) => {
                computes(word.text())
                    || expand::may_refuse_name(word, state, true)
                    || (matched && expand::may_refuse(word, state))
            }
        };
        if refused || state.readonly(assign.name.text()) {
            self.may_stop();
        }
    }

    pub(super) fn words_may_stop(&mut self, words: &[Word]) {
        let state = &self.progress.state;
        if words.iter().any(|word| expand::may_refuse(word, state)) {
            self.may_stop();
        }
    }

    pub(super) fn targets_may_stop(&mut self, targets: &[&Word]) {
        let state = &self.progress.state;
        if targets.iter().any(|word| expand::may_refuse(word, state)) {
            self.may_stop();
        }
    }

    /// The words of a command that matches no pattern against files, such as
    /// `[[ ... ]]`: zsh still looks up the names in them.
    pub(super) fn names_may_stop(&mut self, lists: &[List]) {
        let state = &self.progress.state;
        let named = |text: &str| {
            let operator = matches!(text, "=" | "==" | "=~");
            !operator && expand::may_refuse_name(&script::word(text), state, false)
        };
        if walk::any_word(lists, &named) {
            self.may_stop();
        }
    }

    /// `(( ... ))` as a command.
    pub(super) fn arithmetic_may_stop(&mut self, expression: &str) {
        if divides(expression) {
            self.may_stop();
        }
    }

    pub(super) fn may_stop(&mut self) {
        if !self.dead {
            self.stopped();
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

    /// Runs a script: a file, where an error stops and the caller goes on
    /// after its `source`, or the text of an `eval`, where it stops as well.
    pub(super) fn sourcing<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R {
        let before = std::mem::take(&mut self.stops);
        let result = run(self);
        self.stops = before;
        result
    }
}

// A declaration takes `name=value` as an assignment: no pattern is matched,
// names are looked up. Of `name=(...)` zsh globs the elements, but not
// `[key]=value` ones.
fn declared_may_refuse(word: &Word, state: &State) -> bool {
    let Some((_, value)) = word.text().split_once('=') else {
        return expand::may_refuse(word, state);
    };
    let elements = value
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .filter(|elements| !elements.contains("]="));
    let Some(elements) = elements else {
        return !value.starts_with('(')
            && expand::may_refuse_name(&script::word(value), state, true);
    };
    lexer::words(elements).is_none_or(|words| {
        words
            .iter()
            .any(|word| expand::may_refuse(&script::word(&elements[word.range.clone()]), state))
    })
}

// whether a `$(( ... ))` in the word divides by what may be zero
fn computes(word: &str) -> bool {
    let mut rest = word;
    while let Some(start) = rest.find("$((") {
        let inner = &rest[start + 3..];
        let mut depth = 2_usize;
        let end = inner.char_indices().find_map(|(at, c)| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(at)
        });
        let Some(end) = end else {
            return divides(inner);
        };
        if divides(&inner[..end]) {
            return true;
        }
        rest = &inner[end..];
    }
    false
}

// A division or a remainder is an error when what it divides by is zero, and
// only a number written out is known not to be.
fn divides(expression: &str) -> bool {
    expression.char_indices().any(|(at, c)| {
        let by = expression[at + c.len_utf8()..].trim_start();
        let by = by.strip_prefix('=').unwrap_or(by).trim_start();
        let digits = by.bytes().take_while(u8::is_ascii_digit).count();
        let number = digits > 0
            && by[..digits].bytes().any(|digit| digit != b'0')
            && !by[digits..].starts_with(['#', '.', 'x', 'X']);
        matches!(c, '/' | '%') && !number
    })
}
