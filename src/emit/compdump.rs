//! Keeps each completion dump that `compinit -C` trusts in step with the
//! completion functions on disk; a stale dump is removed, so the next shell
//! rebuilds it with a full `compinit`.
//!
//! A dump is looked for where a `compinit` call of the config keeps it, and
//! is one of these only with its stamp beside it. What a shell compiled from
//! a dump goes with it.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use glob::Pattern;
use serde::{Deserialize, Serialize};

use crate::diag::{Action, IoContext, Result};
use crate::exec::git;
use crate::exec::observe;

const STAMP: &str = ".fpath";

const HEAD: usize = 3;

const ABANDONED: Duration = Duration::from_secs(60);

/// Where a `compinit` call keeps its dump: a directory, and a file name the
/// build may know only in part.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Place {
    dir: PathBuf,
    name: String,
}

impl Place {
    /// The place `path` names, where `wild` stands for each part of it the
    /// build does not know. None when that leaves no directory to look in,
    /// or nothing of the name.
    pub(crate) fn of(path: &str, wild: char) -> Option<Self> {
        let (dir, name) = path.rsplit_once('/')?;
        let known = path.starts_with('/') && !dir.contains(wild) && name.chars().any(|c| c != wild);
        known.then(|| Self {
            dir: PathBuf::from(if dir.is_empty() { "/" } else { dir }),
            name: name
                .split(wild)
                .map(Pattern::escape)
                .collect::<Vec<_>>()
                .join("*"),
        })
    }

    // the dump, its stamp, its wordcode and compdump's staging files
    fn beside(&self) -> Vec<PathBuf> {
        observe::read_dir_matching(&self.dir, &format!("{}*", self.name))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect()
    }

    fn names(&self, dump: &str) -> bool {
        Pattern::new(&self.name).is_ok_and(|name| name.matches(dump))
    }

    fn stamped(&self, beside: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
        let mut stamped: Vec<(PathBuf, PathBuf)> = beside
            .iter()
            .filter_map(|stamp| {
                let dump = file_name(stamp)?.strip_suffix(STAMP)?;
                self.names(dump)
                    .then(|| (stamp.with_file_name(dump), stamp.clone()))
            })
            .collect();
        stamped.sort();
        stamped
    }

    fn is_abandoned(&self, path: &Path, host: &str) -> bool {
        let staging = file_name(path)
            .and_then(|name| name.rsplit_once('.'))
            .filter(|(_, pid)| !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|(rest, _)| rest.strip_suffix(host)?.strip_suffix('.'))
            .is_some_and(|dump| self.names(dump));
        staging
            && observe::symlink_metadata(path)
                .ok()
                .filter(observe::Meta::is_file)
                .and_then(|meta| meta.modified().ok())
                .and_then(|modified| observe::now().duration_since(modified).ok())
                .is_some_and(|age| age > ABANDONED)
    }
}

fn file_name(path: &Path) -> Option<&str> {
    path.file_name().and_then(|name| name.to_str())
}

#[derive(Debug, Default)]
pub(crate) struct Refresh {
    abandoned: Vec<PathBuf>,
    stale: Vec<(PathBuf, PathBuf)>,
    code: Vec<PathBuf>,
    dumps: Vec<PathBuf>,
}

impl Refresh {
    pub(crate) fn dumps(&self) -> &[PathBuf] {
        &self.dumps
    }

    pub(crate) fn apply(&self) -> Result<()> {
        for staging in &self.abandoned {
            remove(staging)?;
        }
        for (dump, stamp) in &self.stale {
            for path in [dump.clone(), wordcode(dump), stamp.clone()] {
                remove(&path)?;
            }
        }
        for code in &self.code {
            remove(code)?;
        }
        Ok(())
    }
}

pub(crate) fn stale(
    places: &[Place],
    host: &str,
    omz: Option<&Path>,
    rebound: &[&Path],
) -> Refresh {
    let mut refresh = Refresh::default();
    let mut seen = BTreeSet::new();
    for place in places {
        let beside = place.beside();
        let abandoned = beside
            .iter()
            .filter(|path| !host.is_empty() && place.is_abandoned(path, host))
            .filter(|path| seen.insert((*path).clone()));
        refresh.abandoned.extend(abandoned.cloned());
        for (dump, stamp) in place.stamped(&beside) {
            if !seen.insert(stamp.clone()) {
                continue;
            }
            let exists = observe::is_file(&dump);
            if exists && !is_stale(&dump, &stamp, omz, rebound) {
                continue;
            }
            if exists {
                refresh.dumps.push(dump.clone());
            }
            let own = beside.iter().filter(|path| is_code_of(path, &stamp));
            refresh.code.extend(own.cloned());
            refresh.stale.push((dump, stamp));
        }
    }
    refresh
}

/// The dump whose stamp was written last.
pub(crate) fn current(places: &[Place]) -> Option<PathBuf> {
    places
        .iter()
        .flat_map(|place| place.stamped(&place.beside()))
        .filter(|(dump, _)| observe::is_file(dump))
        .filter_map(|(dump, stamp)| Some((observe::metadata(&stamp).ok()?.modified().ok()?, dump)))
        .max()
        .map(|(_, dump)| dump)
}

/// Whether `dump` was written with one of `dirs` in its search path.
pub(crate) fn searches(dump: &Path, dirs: &[String]) -> bool {
    observe::read_to_string(&stamp(dump))
        .is_ok_and(|stamp| searched(&stamp).any(|dir| dirs.iter().any(|own| own == dir)))
}

pub(crate) fn stamp(dump: &Path) -> PathBuf {
    PathBuf::from(format!("{}{STAMP}", dump.display()))
}

pub(crate) fn wordcode(dump: &Path) -> PathBuf {
    PathBuf::from(format!("{}.zwc", dump.display()))
}

// the dump's second name and the wordcode a shell compiled from it: the stamp's name and more
fn is_code_of(path: &Path, stamp: &Path) -> bool {
    path.to_str()
        .zip(stamp.to_str())
        .and_then(|(path, stamp)| path.strip_prefix(stamp))
        .is_some_and(|rest| rest.starts_with('.'))
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        removed => removed.context(Action::Remove, path),
    }
}

fn is_stale(dump: &Path, stamp: &Path, omz: Option<&Path>, rebound: &[&Path]) -> bool {
    let (Ok(text), Ok(stamp)) = (observe::read(dump), observe::read_to_string(stamp)) else {
        return true;
    };
    let fpath: Vec<&Path> = searched(&stamp).map(Path::new).collect();
    if fpath.iter().any(|dir| rebound.contains(dir)) {
        return true;
    }
    let text = String::from_utf8_lossy(&text);
    let Some(count) = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("#files: "))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|count| count.parse::<usize>().ok())
    else {
        return true;
    };
    let on_disk = completion_files(fpath.into_iter());
    if on_disk.len() != count {
        return true;
    }
    let names: BTreeSet<&str> = on_disk.iter().map(String::as_str).collect();
    if !dumped_functions(&text)
        .iter()
        .all(|name| names.contains(name))
    {
        return true;
    }
    let recorded = text
        .lines()
        .find_map(|line| line.strip_prefix("#omz revision: "));
    let current = omz.and_then(|omz| git::revision(&omz.join(".git")));
    match (recorded, current) {
        (Some(recorded), Some(current)) => recorded.trim() != current,
        _ => false,
    }
}

// the stamp opens with the time, the shell and what the config adds; the search path ends at a blank line
fn searched(stamp: &str) -> impl Iterator<Item = &str> {
    let head = stamp.split("\n\n").next().unwrap_or_default();
    head.lines().skip(HEAD)
}

#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn completion_files<'a>(fpath: impl Iterator<Item = &'a Path>) -> Vec<String> {
    let mut files = Vec::new();
    for dir in fpath.filter(|dir| !dir.as_os_str().is_empty()) {
        let Ok(entries) = observe::read_dir_named(dir, "_") else {
            continue;
        };
        files.extend(
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| {
                    name.starts_with('_') && !name.ends_with('~') && !name.ends_with(".zwc")
                }),
        );
    }
    files
}

fn dumped_functions(text: &str) -> Vec<&str> {
    let Some(start) = text.find("\nautoload -Uz ") else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for line in text[start + 1..].lines() {
        let continued = line.trim_end().ends_with('\\');
        names.extend(
            line.split_whitespace()
                .filter(|word| word.starts_with('_') && *word != "\\"),
        );
        if !continued {
            break;
        }
    }
    names
}

#[cfg(test)]
#[path = "../../tests/unit/emit/compdump_tests.rs"]
mod tests;
