//! Where a file or a function body may stop before its last statement. What
//! runs afterwards starts from any of those places, so the state at each is
//! joined into the state at the end of the body.
//!
//! A `return` leaves the function or file it stands in. An error, as for a
//! word zsh refuses, also ends there for the build, which then takes the
//! caller as one that may stop; but it ends sooner where zsh stops it: at
//! the end of the text of an `eval`.

use super::Compiler;
use crate::eval::state::State;

pub(super) struct Exit {
    state: State,
    stopped: bool,
}

impl Compiler {
    /// Runs a body a `return` leaves. Tells whether every path through it
    /// ended, and whether any left it early.
    pub(super) fn body(&mut self, run: impl FnOnce(&mut Self) -> bool) -> (bool, bool) {
        self.progress.exits.push(Vec::new());
        let ended = run(self);
        let exits = self.progress.exits.pop().unwrap_or_default();
        let left = !exits.is_empty();
        self.joined(ended, exits);
        (ended, left)
    }

    /// Notes that the body being run may be left at this place by a `return`.
    pub(super) fn leaves(&mut self) {
        self.left(false);
    }

    /// Notes that an error may end the body being run at this place.
    pub(super) fn stopped(&mut self) {
        self.left(true);
    }

    fn left(&mut self, stopped: bool) {
        let state = self.progress.state.clone();
        if let Some(exits) = self.progress.exits.last_mut() {
            exits.push(Exit { state, stopped });
        }
    }

    /// Runs the first part of `{ ... } always { ... }`: zsh runs the second
    /// part however the first is left, so the places that leave it lead
    /// there. Tells whether the first part ended, whether a `return` left
    /// it, and whether an error did.
    pub(super) fn tried(&mut self, run: impl FnOnce(&mut Self) -> bool) -> (bool, bool, bool) {
        let mark = self.progress.exits.last().map_or(0, Vec::len);
        let ended = run(self);
        let left = self.since(mark, |_| true);
        let returned = left.iter().any(|exit| !exit.stopped);
        let stopped = left.iter().any(|exit| exit.stopped);
        self.joined(ended, left);
        (ended, returned, stopped)
    }

    /// Runs the text of an `eval`: an error in it ends the text and no more,
    /// so the places it may stop at lead to what follows the `eval`. Tells
    /// whether every path through the text ended the body around it.
    pub(super) fn evaluated(&mut self, run: impl FnOnce(&mut Self) -> bool) -> bool {
        let mark = self.progress.exits.last().map_or(0, Vec::len);
        let ended = run(self);
        let stopped = self.since(mark, |exit| exit.stopped);
        let goes_on = !stopped.is_empty();
        self.joined(ended, stopped);
        ended && !goes_on
    }

    /// How many places the body being run may be left at so far.
    pub(super) fn exits(&self) -> usize {
        self.progress.exits.last().map_or(0, Vec::len)
    }

    /// Changes the states that left the body being run since `mark`: what
    /// zsh puts back however code ends is put back in them too.
    pub(super) fn left_since(&mut self, mark: usize, change: impl Fn(&mut State)) {
        let exits = self.progress.exits.last_mut();
        for exit in exits.into_iter().flatten().skip(mark) {
            change(&mut exit.state);
        }
    }

    fn since(&mut self, mark: usize, taken: impl Fn(&Exit) -> bool) -> Vec<Exit> {
        let Some(exits) = self.progress.exits.last_mut() else {
            return Vec::new();
        };
        let later = exits.split_off(mark.min(exits.len()));
        let (taken, kept): (Vec<Exit>, Vec<Exit>) = later.into_iter().partition(taken);
        exits.extend(kept);
        taken
    }

    // the state after a body that ended on every path is that of its exits alone
    fn joined(&mut self, ended: bool, exits: Vec<Exit>) {
        let mut exits = exits.into_iter();
        if ended && let Some(first) = exits.next() {
            self.progress.state = first.state;
        }
        for exit in exits {
            self.progress.state.merge(&exit.state);
        }
    }
}
