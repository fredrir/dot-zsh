//! What a compile takes for granted so that it need not wait for it: that zsh
//! reads an alias expansion as the compiler does, and that a completion job
//! writes its file. The jobs run beside the compile, and zsh is asked about
//! every expansion together once the compile is done.
//!
//! When all of it held, the compile is the one that waiting for each answer
//! would have made, since nothing else told the two apart, and each answer is
//! kept as if it had been waited for. When any of it did not, the build drops
//! that compile with all it asked and compiles again, waiting for each answer;
//! what the dropped compile ran is not run again, except a job that failed.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::thread::{self, JoinHandle};

use super::cache::{Key, Outcome};
use super::observe;
use super::probe::{self, Check};

pub(crate) struct Ahead {
    checks: BTreeMap<Key, Check>,
    jobs: BTreeMap<Key, JoinHandle<Option<Outcome>>>,
    broken: bool,
    taken: Rc<Cell<bool>>,
}

impl Ahead {
    /// `taken` is set once anything is taken for granted.
    pub(super) fn new(taken: &Rc<Cell<bool>>) -> Self {
        Self {
            checks: BTreeMap::new(),
            jobs: BTreeMap::new(),
            broken: false,
            taken: Rc::clone(taken),
        }
    }

    pub(super) fn assume(&mut self, key: &Key, check: impl FnOnce() -> Check) -> bool {
        self.taken.set(true);
        if !self.broken {
            self.checks.entry(key.clone()).or_insert_with(check);
        }
        true
    }

    pub(super) fn start(
        &mut self,
        key: &Key,
        job: impl FnOnce() -> Option<Outcome> + Send + 'static,
    ) -> bool {
        self.taken.set(true);
        if !self.broken && !self.jobs.contains_key(key) {
            match thread::Builder::new().spawn(|| observe::aside(job)) {
                Ok(job) => drop(self.jobs.insert(key.clone(), job)),
                Err(_) => self.broken = true,
            }
        }
        true
    }

    /// Waits for the jobs and returns what each wrote. One that wrote nothing
    /// breaks the compile, which from then on starts nothing more.
    pub(super) fn join(&mut self) -> Vec<(Key, Outcome)> {
        let mut wrote = Vec::new();
        for (key, job) in std::mem::take(&mut self.jobs) {
            match job.join() {
                Ok(Some(outcome @ Ok(_))) => wrote.push((key, outcome)),
                _ => self.broken = true,
            }
        }
        wrote
    }

    /// Whether all that was taken for granted held, and the answers zsh gave.
    pub(super) fn settle(mut self) -> (bool, Vec<(Key, Outcome)>) {
        let waited = self.jobs.is_empty();
        let mut answers = self.join();
        let mut held = waited && !self.broken;
        let (keys, checks): (Vec<Key>, Vec<Check>) =
            std::mem::take(&mut self.checks).into_iter().unzip();
        let printed = observe::aside(|| probe::same_expansions(&checks));
        for (key, printed) in keys.into_iter().zip(printed) {
            held &= printed.as_deref().is_some_and(probe::same);
            answers.extend(printed.map(|printed| (key, Ok(printed))));
        }
        (held, answers)
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.join();
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/ahead_tests.rs"]
mod tests;
