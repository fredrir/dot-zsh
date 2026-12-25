//! Where a file or a function body may stop before its last statement. What
//! runs afterwards starts from any of those places, so the state at each is
//! joined into the state at the end of the body.

use super::Compiler;

impl Compiler {
    /// Runs a body a `return` leaves. Tells whether every path through it
    /// ended, and whether any left it by a `return`.
    pub(super) fn body(&mut self, run: impl FnOnce(&mut Self) -> bool) -> (bool, bool) {
        self.progress.exits.push(Vec::new());
        let ended = run(self);
        let exits = self.progress.exits.pop().unwrap_or_default();
        let left = !exits.is_empty();
        let mut exits = exits.into_iter();
        if ended && let Some(first) = exits.next() {
            self.progress.state = first;
        }
        for state in exits {
            self.progress.state.merge(&state);
        }
        (ended, left)
    }

    /// Notes that the body being run may be left at this place.
    pub(super) fn leaves(&mut self) {
        let state = self.progress.state.clone();
        if let Some(exits) = self.progress.exits.last_mut() {
            exits.push(state);
        }
    }

    /// Runs the first part of `{ ... } always { ... }`: zsh runs the second
    /// part however the first is left, so the places that leave it lead
    /// there. Tells whether the first part ended, and whether any place left it.
    pub(super) fn tried(&mut self, run: impl FnOnce(&mut Self) -> bool) -> (bool, bool) {
        let mark = self.progress.exits.last().map_or(0, Vec::len);
        let ended = run(self);
        let Some(exits) = self.progress.exits.last_mut() else {
            return (ended, false);
        };
        let mut left = exits
            .split_off(mark.min(exits.len()))
            .into_iter()
            .peekable();
        let any = left.peek().is_some();
        if ended && let Some(first) = left.next() {
            self.progress.state = first;
        }
        for state in left {
            self.progress.state.merge(&state);
        }
        (ended, any)
    }
}
