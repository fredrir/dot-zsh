//! Command output kept between builds. Like `cached_eval`'s runtime cache,
//! an entry holds until the program changes, and also until its environment does.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};

use super::process::output;
use serde::{Deserialize, Serialize};

use super::env::Vars;
use super::git;
use super::observe;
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

#[derive(Serialize, Deserialize)]
struct Entry {
    key: Key,
    outcome: Outcome,
}

#[derive(Default)]
pub(crate) struct Cache {
    path: Option<PathBuf>,
    stored: BTreeMap<Key, Outcome>,
    used: BTreeMap<Key, Outcome>,
    ran: bool,
}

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
        Self {
            path: Some(path),
            stored,
            used: BTreeMap::new(),
            ran: false,
        }
    }

    /// Whether a command ran whose output only `save` hands to the next build.
    pub(crate) fn ran(&self) -> bool {
        self.ran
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
        if let Some(outcome) = self.used.get(&key).or_else(|| self.stored.get(&key)) {
            let outcome = outcome.clone();
            self.used.insert(key, outcome.clone());
            return Ok(outcome);
        }
        let outcome = observe::aside(run).inspect_err(|_| observe::volatile())?;
        self.ran = true;
        self.used.insert(key, outcome.clone());
        Ok(outcome)
    }

    /// Whether `key` holds a yes from an earlier build or this one.
    pub(crate) fn confirmed(&mut self, key: &Key) -> bool {
        let known = self.used.get(key).or_else(|| self.stored.get(key)).cloned();
        match known {
            Some(yes @ Ok(_)) => {
                self.used.insert(key.clone(), yes);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn confirm(&mut self, key: Key) {
        self.ran = true;
        self.used.insert(key, Ok(String::new()));
    }

    pub(crate) fn save(&self) -> Result<bool> {
        let Some(path) = &self.path else {
            return Ok(false);
        };
        if self.used == self.stored {
            return Ok(false);
        }
        let entries: Vec<Entry> = self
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
    if !captured.status.success() {
        return Ok(Err(format!("{shown}: {}", captured.status)));
    }
    if captured.stdout_truncated {
        return Ok(Err(format!("{shown}: output too large")));
    }
    Ok(String::from_utf8(captured.stdout).map_err(|_| format!("{shown}: output not UTF-8")))
}

#[cfg(test)]
#[path = "../../tests/unit/exec/cache_tests.rs"]
mod tests;
