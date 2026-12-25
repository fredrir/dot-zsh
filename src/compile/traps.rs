//! Traps that fire at points the build does not know. A `DEBUG` or `ZERR`
//! trap runs between any two commands, so nothing is known once one is set.
//! A trap on a signal runs when the signal comes, which may be never: the
//! build takes its code as code that may have run where the trap is set,
//! so what it assigns is not known from there. A function named `TRAPNAME`
//! is the trap for `NAME` like `trap ... NAME`.

use crate::syntax::{List, Word};

use super::{Compiler, Cx};
use crate::diag::Unknowable;
use crate::eval::expand;
use crate::syntax::edits::Edits;
use crate::syntax::script::Script;

enum Fires {
    // at the end of the shell or of a function: followed where it is set
    Leaving,
    Anywhere,
    Signalled,
}

fn fires(signal: &str) -> Fires {
    match signal.strip_prefix("SIG").unwrap_or(signal) {
        "EXIT" | "0" => Fires::Leaving,
        "DEBUG" | "ZERR" | "ERR" => Fires::Anywhere,
        _ => Fires::Signalled,
    }
}

impl Compiler {
    /// `trap CODE SIGNAL...` with a signal among them.
    pub(super) fn signal_trap(&mut self, args: &[Word], cx: &Cx) {
        let state = &self.progress.state;
        let Some((code, signals)) = args.split_first() else {
            return;
        };
        let signals: Option<Vec<String>> = signals
            .iter()
            .map(|signal| expand::arg(signal, state))
            .collect();
        let signalled = signals.as_ref().is_none_or(|signals| {
            signals
                .iter()
                .any(|signal| matches!(fires(signal), Fires::Signalled))
        });
        let code = expand::arg(code, state);
        if !signalled || matches!(code.as_deref(), Some("-" | "")) {
            return;
        }
        let Some(script) = code.and_then(|code| Script::parse(code).ok()) else {
            self.lose("trap", Unknowable::Fires);
            self.unknown_code();
            return;
        };
        let inner = Cx {
            analysis: true,
            ..*cx
        };
        self.may_run(|this| {
            let lists = &script.program.lists;
            this.body(|this| this.lists(&script, lists, false, &mut Edits::default(), &inner));
        });
    }

    /// A function defined under the name `TRAP` and `signal`.
    pub(super) fn trap_function(&mut self, name: &str, signal: &str, body: &[List], cx: &Cx) {
        match fires(signal) {
            Fires::Leaving => {}
            Fires::Anywhere => {
                self.lose(name, Unknowable::Fires);
                self.unknown_code();
            }
            Fires::Signalled => self.may_run(|this| this.call(name, body, &[], cx)),
        }
    }

    fn may_run(&mut self, run: impl FnOnce(&mut Self)) {
        let before = self.progress.state.clone();
        run(self);
        self.progress.state.merge(&before);
    }
}
