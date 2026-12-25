//! Keeps each completion dump that `compinit -C` trusts in step with the
//! completion functions on disk; a stale dump is removed, so the next shell
//! rebuilds it with a full `compinit`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::diag::{Action, IoContext, Result};
use crate::exec::git;
use crate::exec::observe;

const STAMP: &str = ".fpath";

const DUMP: &str = ".zcompdump";

const HEAD: usize = 3;

const ABANDONED: Duration = Duration::from_secs(60);

#[derive(Debug, Default)]
pub(crate) struct Refresh {
    abandoned: Vec<PathBuf>,
    stale: Vec<(PathBuf, PathBuf)>,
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
        Ok(())
    }
}

pub(crate) fn stale(dir: &Path, host: &str, omz: Option<&Path>, rebound: &[&Path]) -> Refresh {
    let Ok(entries) = observe::read_dir_named(dir, DUMP) else {
        return Refresh::default();
    };
    let paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    let abandoned = match host.is_empty() {
        true => Vec::new(),
        false => paths
            .iter()
            .filter(|path| is_abandoned(path, host))
            .cloned()
            .collect(),
    };
    let mut refresh = Refresh {
        abandoned,
        ..Refresh::default()
    };
    for (dump, stamp) in stamped(paths) {
        let exists = observe::is_file(&dump);
        if exists && !is_stale(&dump, &stamp, omz, rebound) {
            continue;
        }
        if exists {
            refresh.dumps.push(dump.clone());
        }
        refresh.stale.push((dump, stamp));
    }
    refresh
}

pub(crate) fn current(dir: &Path) -> Option<PathBuf> {
    let paths = observe::read_dir_named(dir, DUMP)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path());
    stamped(paths)
        .into_iter()
        .filter(|(dump, _)| observe::is_file(dump))
        .filter_map(|(dump, stamp)| Some((observe::metadata(&stamp).ok()?.modified().ok()?, dump)))
        .max()
        .map(|(_, dump)| dump)
}

pub(crate) fn stamp(dump: &Path) -> PathBuf {
    PathBuf::from(format!("{}{STAMP}", dump.display()))
}

fn stamped(paths: impl IntoIterator<Item = PathBuf>) -> Vec<(PathBuf, PathBuf)> {
    let mut stamps: Vec<PathBuf> = paths
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(DUMP) && name.ends_with(STAMP))
        })
        .collect();
    stamps.sort();
    stamps
        .into_iter()
        .map(|stamp| {
            let dump = PathBuf::from(stamp.to_string_lossy().trim_end_matches(STAMP).to_string());
            (dump, stamp)
        })
        .collect()
}

fn is_abandoned(path: &Path, host: &str) -> bool {
    let staging = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.rsplit_once('.'))
        .filter(|(_, pid)| !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|(rest, _)| rest.strip_suffix(host)?.strip_suffix('.'))
        .is_some_and(|dump| dump.starts_with(DUMP));
    staging
        && observe::symlink_metadata(path)
            .ok()
            .filter(observe::Meta::is_file)
            .and_then(|meta| meta.modified().ok())
            .and_then(|modified| observe::now().duration_since(modified).ok())
            .is_some_and(|age| age > ABANDONED)
}

pub(crate) fn wordcode(dump: &Path) -> PathBuf {
    PathBuf::from(format!("{}.zwc", dump.display()))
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
