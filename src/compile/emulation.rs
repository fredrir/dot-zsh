//! `emulate`, and text zsh reads under another emulation than its own.
//!
//! `emulate MODE -c CODE` runs CODE under the emulation and puts every
//! option back when the code has run, however it ends: at its last
//! statement, at an error, at a `return`. What the code sets otherwise
//! stays set, and a function it defines runs under that emulation wherever
//! it is called. `emulate -L MODE` in a function holds until the function
//! returns. `emulate MODE` holds for what zsh reads next.
//!
//! Under `sh`, `ksh` or `csh` zsh reads text by other rules than the build
//! does: words split and match files otherwise, an assignment in front of
//! a function or a special builtin stays, `.` of a file that is not there
//! ends the file that asks for it. So the build reads such text for the
//! names it may set and not for what it sets them to: every parameter it
//! assigns is unknown, and a function it defines is one the build has not
//! read once the emulation is over. The statements stay as written, and
//! no file is compiled into the bundle there, since zsh parses it under
//! the emulation when it runs. A text is followed only when zsh, asked
//! for the function it makes of the text under the emulation and under
//! its own, makes the same one.

use std::path::Path;

use crate::syntax::{Simple, Word};

use super::arguments::runs_command;
use super::ledger::{Key, Namespace, Touch};
use super::{Compiler, Cx, rules};
use crate::diag::{Declined, Unknowable};
use crate::eval::options::{Emulation, Opt};
use crate::eval::state::{State, Under};
use crate::exec::probe;
use crate::syntax::known::Known;
use crate::syntax::script::Script;

// the builtins `posix_builtins` has an error end the file being read for
const SPECIAL: &[&str] = &[
    ".", ":", "break", "continue", "declare", "eval", "exit", "export", "integer", "local",
    "readonly", "return", "set", "shift", "source", "times", "trap", "unset",
];

/// `emulate [-R] MODE [-o NAME | +o NAME]... -c CODE`, with the words in
/// front of its `-c` read.
pub(super) struct Code {
    words: Vec<String>,
    text: Option<String>,
}

/// The call when its words are those of `emulate` running code: any other
/// spelling zsh may refuse or read another way.
pub(super) fn code(values: &[Option<String>]) -> Option<Code> {
    let at = values
        .iter()
        .position(|value| value.as_deref() == Some("-c"))?;
    let [text] = &values[at + 1..] else {
        return None;
    };
    let words: Vec<String> = values[..at].iter().cloned().collect::<Option<_>>()?;
    let (mode, switches) = match words.as_slice() {
        [reset, mode, switches @ ..] if reset == "-R" => (mode, switches),
        [mode, switches @ ..] => (mode, switches),
        [] => return None,
    };
    let named = !mode.is_empty() && !mode.starts_with(['-', '+']);
    let switched = switches
        .chunks(2)
        .all(|switch| matches!(switch, [sign, _] if sign == "-o" || sign == "+o"));
    (named && switched).then(|| Code {
        words,
        text: text.clone(),
    })
}

// `emulate [-L] [-R] zsh`, which sets zsh's own emulation and nothing else
fn own(values: &[Option<String>]) -> bool {
    let words: Option<Vec<&str>> = values.iter().map(Option::as_deref).collect();
    let flags = |word: &&str| matches!(*word, "-L" | "-R" | "-LR" | "-RL");
    match words.as_deref().map(|words| words.split_last()) {
        Some(Some((mode, front))) => *mode == "zsh" && front.iter().all(flags),
        _ => false,
    }
}

impl Compiler {
    pub(super) fn emulate(&mut self, args: &[Word], effects: &[(Touch, Key)], cx: &Cx) {
        let values = self.values(args);
        if let Some(code) = code(&values) {
            return self.emulate_code(&code, cx);
        }
        self.progress.state.options.command(Known::Emulate, &values);
        if values.iter().any(|value| runs_command(value.as_deref())) {
            self.apply(effects);
        }
        if cx.scope.startup && self.emulation_stays() {
            self.progress.refusals.push(Declined::Emulate);
        }
    }

    // whether the emulation holds for what zsh reads after the statement: the rest of its
    // file, which the bundle would hold parsed under zsh's own
    pub(super) fn emulation_stays(&self) -> bool {
        let state = &self.progress.state;
        let local = state.in_function() && state.options.get(Opt::LocalOptions) == Some(true);
        state.emulated() && !local
    }

    fn emulate_code(&mut self, code: &Code, cx: &Cx) {
        let state = &mut self.progress.state;
        let saved = (state.options.clone(), state.alias_table.option);
        state.options.emulate_code(&code.words);
        super::aliases::emulated(&code.words, &mut state.alias_table.option);
        let changed = self.sticky.emulation_changed;
        let options = self.progress.ledger.option_mark();
        let left = self.exits();
        self.emulating += 1;
        rules::text(self, "emulate", code.text.clone(), cx);
        self.emulating -= 1;
        self.progress.ledger.undo_options(&options);
        self.sticky.emulation_changed = changed;
        let resume = |state: &mut State| {
            state.options.resume(&saved.0);
            state.alias_table.option = saved.1;
        };
        resume(&mut self.progress.state);
        self.left_since(left, resume);
    }

    /// Whether any statement here may be the last its text runs: under an
    /// emulation where the build does not know which errors end a text.
    pub(super) fn stops_anywhere(&self) -> bool {
        let emulation = self.progress.state.options.emulation();
        emulation.is_some_and(|emulation| !emulation.posix())
    }

    /// Whether errors end a text here as `sh` and `ksh` have it.
    pub(super) fn posix(&self) -> bool {
        let emulation = self.progress.state.options.emulation();
        emulation.is_some_and(Emulation::posix)
    }

    /// Under `sh` and `ksh` a special builtin that cannot redirect ends the
    /// file being read, as `exec` does.
    pub(super) fn redirect_may_stop(&mut self, name: &str, simple: &Simple) {
        let special = SPECIAL.contains(&name) || name == "exec";
        if special && !simple.redirects.is_empty() && self.posix() {
            self.may_stop();
        }
    }

    /// The emulation a function defined here is defined under.
    pub(super) fn defines_under(&self) -> Under {
        match self.progress.state.options.emulation() {
            Some(emulation) => Under::Other(emulation.clone()),
            None if self.emulating > 0 => Under::Code,
            None => Under::Own,
        }
    }

    /// Whether zsh reads the text under the emulation in effect as the
    /// build reads it. Without a zsh to ask, or with an emulation the build
    /// cannot name, it does not know.
    pub(super) fn reads_alike(&mut self, script: &Script) -> bool {
        let words = match self.progress.state.options.emulation() {
            None => return true,
            Some(Emulation::Set(words)) => words.clone(),
            Some(Emulation::Unnamed) => return false,
        };
        if script.program.lists.is_empty() {
            return true;
        }
        let Some(zsh) = self.inputs.zsh().map(Path::to_path_buf) else {
            return false;
        };
        probe::reads_alike(&zsh, &words, &script.text, &mut self.folder)
    }

    /// A statement of this text has put another emulation in effect, and
    /// zsh reads the rest of the text under it. Compiled into the bundle the
    /// text would have been parsed under zsh's own, so a text zsh reads
    /// otherwise there stays a file for zsh to read. One that is not
    /// compiled is not followed either.
    pub(super) fn emulation_begins(&mut self, script: &Script, cx: &Cx) {
        if self.reads_alike(script) {
            return;
        }
        if cx.analysis {
            self.lose("emulate", Unknowable::Emulated);
            self.unknown_code();
        } else {
            self.misread.get_or_insert(Declined::Emulated);
        }
    }

    /// A call under another emulation of a function the build would follow
    /// by what its body names, without walking it: the names do not tell
    /// what stays set there.
    pub(super) fn call_unfollowed(&mut self, name: &str, walked: bool) -> bool {
        let state = &self.progress.state;
        let followed = |function| state.follows(function);
        let summed = !walked && state.functions.get(name).is_some_and(followed);
        let unfollowed = state.emulated() && summed;
        if unfollowed {
            self.lose(name, Unknowable::FunctionEmulated);
            self.unknown_code();
        }
        unfollowed
    }

    /// A command that sets options under another emulation: what zsh reads
    /// after it, it reads by rules the build asked nothing about. Not so
    /// `emulate zsh`: the text was asked about for zsh's own emulation.
    pub(super) fn options_change(
        &mut self,
        name: &str,
        args: &[Word],
        effects: &[(Touch, Key)],
    ) -> bool {
        let sets = |(touch, (kind, _)): &(Touch, Key)| {
            *touch == Touch::Define && *kind == Namespace::Option
        };
        let command = Known::parse(name);
        let named = matches!(
            command,
            Some(
                Known::Setopt
                    | Known::Unsetopt
                    | Known::Set
                    | Known::Emulate
                    | Known::Disable
                    | Known::Enable
            )
        );
        let own = command == Some(Known::Emulate) && own(&self.values(args));
        let changes = named && !own && self.progress.state.emulated() && effects.iter().any(sets);
        if changes {
            self.lose(name, Unknowable::OptionsEmulated);
            self.unknown_code();
        }
        changes
    }
}

#[cfg(test)]
#[path = "../../tests/unit/compile/emulation_tests.rs"]
mod tests;
