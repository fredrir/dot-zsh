//! Command output kept between builds. Like `cached_eval`'s runtime cache,
//! an entry holds until the program changes, and also until its environment does.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use super::process::output;
use serde::{Deserialize, Serialize};

use super::ahead::Ahead;
use super::env::Vars;
use super::git;
use super::observe;
use super::probe::Check;
use crate::diag::{Error, Result};
use crate::syntax::script;

pub(crate) const FILE: &str = "commands.json";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Key {
    argv: Vec<String>,
    program: PathBuf,
    modified: (u64, u32),
    size: u64,
    revision: Option<String>,
    env: String,
}

impl Key {
    pub(crate) fn new(argv: &[String], program: &Path, env: &Vars) -> Option<Self> {
        let program = observe::canonicalize(program).ok()?;
        let meta = observe::metadata(&program).ok()?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let revision = if is_script(&program) {
            Some(git::revision(&git::dir(program.parent()?)?)?)
        } else {
            None
        };
        Some(Self {
            argv: argv.to_vec(),
            program,
            modified: (modified.as_secs(), modified.subsec_nanos()),
            size: meta.len(),
            revision,
            env: format!(
                "{:016x}",
                script::hash(
                    &env.iter()
                        .map(|(name, value)| {
                            format!("{}={}\0", name.to_string_lossy(), value.to_string_lossy())
                        })
                        .collect::<String>()
                )
            ),
        })
    }
}

fn is_script(program: &Path) -> bool {
    observe::head(program, 2).is_some_and(|magic| magic == b"#!")
}

pub(crate) type Outcome = Result<String, String>;

/// A command the cache does not keep: its words, program and environment, and
/// whether its output was asked for to be kept.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Unkept(Vec<String>, PathBuf, Vars, bool);

impl Unkept {
    pub(crate) fn new(argv: &[String], program: &Path, env: &Vars, keep: bool) -> Self {
        Self(argv.to_vec(), program.to_path_buf(), env.clone(), keep)
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    key: Key,
    outcome: Outcome,
}

#[derive(Default)]
struct Kept {
    path: Option<PathBuf>,
    stored: BTreeMap<Key, Outcome>,
    used: BTreeMap<Key, Outcome>,
    found: BTreeMap<Key, Outcome>,
    unkept: BTreeMap<Unkept, Outcome>,
    found_unkept: BTreeMap<Unkept, Outcome>,
    ahead: Option<Ahead>,
}

impl Kept {
    fn known(&self, key: &Key) -> Option<&Outcome> {
        let kept = self.used.get(key).or_else(|| self.stored.get(key));
        kept.or_else(|| self.found.get(key))
    }
}

/// A handle on the kept commands of one compile; its clones are the same
/// cache, so that code the compiler calls without handing it the cache can
/// keep its answers there too.
#[derive(Default, Clone)]
pub(crate) struct Cache(Rc<RefCell<Kept>>);

impl Cache {
    pub(crate) fn load(path: PathBuf) -> Self {
        let stored = observe::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<Entry>>(&bytes).ok())
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|entry| (entry.key, entry.outcome))
                    .collect()
            })
            .unwrap_or_default();
        Self::of(Kept {
            path: Some(path),
            stored,
            ..Kept::default()
        })
    }

    fn of(kept: Kept) -> Self {
        Self(Rc::new(RefCell::new(kept)))
    }

    /// This cache for a compile that takes for granted what `ahead` describes.
    pub(crate) fn ahead(self, taken: &Rc<Cell<bool>>) -> Self {
        self.0.borrow_mut().ahead = Some(Ahead::new(taken));
        self
    }

    /// A cache of its own that holds what this one holds now, for a compile
    /// that starts over.
    pub(crate) fn again(&self) -> Self {
        let kept = self.0.borrow();
        Self::of(Kept {
            path: kept.path.clone(),
            stored: kept.stored.clone(),
            used: kept.used.clone(),
            found: kept.found.clone(),
            unkept: BTreeMap::new(),
            found_unkept: kept.found_unkept.clone(),
            ahead: None,
        })
    }

    /// What `dropped`, the cache of a compile that was dropped, ran or looked
    /// up need not be run again: it is found as if it had just been run.
    /// Whatever that compile left running is waited for first.
    pub(crate) fn knowing(self, dropped: Option<Cache>) -> Self {
        if let Some(mut dropped) = dropped {
            dropped.join();
            let mut dropped = dropped.0.borrow_mut();
            let mut kept = self.0.borrow_mut();
            kept.found.extend(std::mem::take(&mut dropped.used));
            kept.found_unkept
                .extend(std::mem::take(&mut dropped.unkept));
        }
        self
    }

    /// Runs a command the cache does not keep, unless a compile of this build
    /// that was dropped ran it.
    pub(crate) fn run_unkept<E>(
        &mut self,
        command: Unkept,
        run: impl FnOnce() -> Result<Outcome, E>,
    ) -> Result<Outcome, E> {
        observe::volatile();
        if let Some(outcome) = self.0.borrow().found_unkept.get(&command) {
            return Ok(outcome.clone());
        }
        let outcome = run()?;
        let mut kept = self.0.borrow_mut();
        if kept.ahead.is_some() {
            kept.unkept.insert(command, outcome.clone());
        }
        Ok(outcome)
    }

    fn known(&self, key: &Key) -> Option<Outcome> {
        self.0.borrow().known(key).cloned()
    }

    /// Whether `key`, whose answer is not known, is taken to have the answer
    /// `check` passes with; zsh is asked when the compile is done.
    pub(crate) fn assume(&mut self, key: &Key, check: impl FnOnce() -> Check) -> bool {
        let mut kept = self.0.borrow_mut();
        kept.known(key).is_none()
            && kept
                .ahead
                .as_mut()
                .is_some_and(|ahead| ahead.assume(key, check))
    }

    /// Whether `job`, whose outcome is not known, now runs beside the compile
    /// and is taken to end well.
    pub(crate) fn start(
        &mut self,
        key: &Key,
        job: impl FnOnce() -> Option<Outcome> + Send + 'static,
    ) -> bool {
        let mut kept = self.0.borrow_mut();
        kept.known(key).is_none()
            && kept
                .ahead
                .as_mut()
                .is_some_and(|ahead| ahead.start(key, job))
    }

    /// Waits for the jobs started; what each wrote is then as if run in turn.
    pub(crate) fn join(&mut self) {
        let ahead = self.0.borrow_mut().ahead.take();
        let Some(mut ahead) = ahead else {
            return;
        };
        let wrote = ahead.join();
        let mut kept = self.0.borrow_mut();
        kept.used.extend(wrote);
        kept.ahead = Some(ahead);
    }

    /// The outcome of a job that was started and has been waited for.
    pub(crate) fn wrote(&self, key: &Key) -> Option<String> {
        let kept = self.0.borrow();
        kept.used.get(key).and_then(|outcome| outcome.clone().ok())
    }

    /// Asks what was taken for granted; whether all of it held.
    pub(crate) fn settle(&mut self) -> bool {
        let ahead = self.0.borrow_mut().ahead.take();
        let Some(ahead) = ahead else {
            return true;
        };
        let (held, answers) = ahead.settle();
        self.0.borrow_mut().used.extend(answers);
        held
    }

    pub(crate) fn get_or_run<E>(
        &mut self,
        key: Option<Key>,
        run: impl FnOnce() -> Result<Outcome, E>,
    ) -> Result<Outcome, E> {
        let Some(key) = key else {
            observe::volatile();
            return run();
        };
        if let Some(outcome) = self.known(&key) {
            self.0.borrow_mut().used.insert(key, outcome.clone());
            return Ok(outcome);
        }
        let outcome = observe::aside(run).inspect_err(|_| observe::volatile())?;
        self.0.borrow_mut().used.insert(key, outcome.clone());
        Ok(outcome)
    }

    /// Whether `key` holds a yes from an earlier build or this one.
    pub(crate) fn confirmed(&mut self, key: &Key) -> bool {
        match self.known(key) {
            Some(yes @ Ok(_)) => {
                self.0.borrow_mut().used.insert(key.clone(), yes);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn confirm(&mut self, key: Key) {
        self.0.borrow_mut().used.insert(key, Ok(String::new()));
    }

    pub(crate) fn save(&self) -> Result<bool> {
        let kept = self.0.borrow();
        let Some(path) = &kept.path else {
            return Ok(false);
        };
        if kept.used == kept.stored {
            return Ok(false);
        }
        let entries: Vec<Entry> = kept
            .used
            .iter()
            .map(|(key, outcome)| Entry {
                key: key.clone(),
                outcome: outcome.clone(),
            })
            .collect();
        let text = serde_json::to_string(&entries).map_err(|source| Error::Encode {
            path: path.clone(),
            source,
        })?;
        super::write_atomic(path, &text)?;
        observe::wrote(path, text.as_bytes());
        Ok(true)
    }
}

pub(super) fn run(
    argv: &[String],
    program: &Path,
    env: &Vars,
    timeout: Duration,
) -> Result<Outcome> {
    let shown = argv.join(" ");
    let mut command = Command::new(program);
    command
        .args(&argv[1..])
        .env_clear()
        .envs(env)
        .stdin(Stdio::null());
    let captured = output(&mut command, timeout).map_err(|source| Error::Run {
        command: shown.clone(),
        source,
    })?;
    match captured.status.code() {
        Some(0) => {}
        Some(code) if code < UNFINISHED => {
            return Ok(Err(format!("{shown}: {}", captured.status)));
        }
        _ => {
            let source = io::Error::other(format!("ended by {}", captured.status));
            return Err(Error::Run {
                command: shown,
                source,
            });
        }
    }
    if captured.stdout_truncated {
        return Ok(Err(format!("{shown}: {TOO_LARGE}")));
    }
    Ok(String::from_utf8(captured.stdout).map_err(|_| format!("{shown}: {NOT_TEXT}")))
}

// a status from here up is a signal's, or the shell's for a command it could not run
const UNFINISHED: i32 = 128;

const TOO_LARGE: &str = "output too large";

const NOT_TEXT: &str = "output not UTF-8";

/// Why the build could not hold what a command printed, when that is the
/// failure kept for it: the command itself did not fail.
pub(crate) fn unheld(failure: &str) -> Option<&'static str> {
    let reasons = [TOO_LARGE, NOT_TEXT].into_iter();
    let mut held = reasons.filter(|reason| {
        let command = failure.strip_suffix(reason);
        command.is_some_and(|command| command.ends_with(": "))
    });
    held.next()
}

#[cfg(test)]
#[path = "../../tests/unit/exec/cache_tests.rs"]
mod tests;
