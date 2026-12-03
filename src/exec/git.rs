//! Commits read straight from a git directory, without running git.

use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn dir(path: &Path) -> Option<PathBuf> {
    let git = path
        .ancestors()
        .map(|dir| dir.join(".git"))
        .find(|git| fs::symlink_metadata(git).is_ok())?;
    match git.is_dir() {
        true => Some(git),
        false => linked(&git),
    }
}

fn linked(file: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(file).ok()?;
    let target = text.lines().next()?.strip_prefix("gitdir: ")?.trim_end();
    let git = file.parent()?.join(target);
    (!target.is_empty() && git.is_dir()).then_some(git)
}

pub(crate) fn revision(git: &Path) -> Option<String> {
    let head = fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(reference) = head.strip_prefix("ref: ") else {
        return Some(head.to_string());
    };
    let common = fs::read_to_string(git.join("commondir"))
        .map_or_else(|_| git.to_path_buf(), |dir| git.join(dir.trim_end()));
    for dir in [git, &common] {
        if let Ok(commit) = fs::read_to_string(dir.join(reference)) {
            return Some(commit.trim().to_string());
        }
    }
    fs::read_to_string(common.join("packed-refs"))
        .ok()?
        .lines()
        .find_map(|line| {
            line.split_once(' ')
                .filter(|(_, name)| *name == reference)
                .map(|(commit, _)| commit.to_string())
        })
}

#[cfg(test)]
#[path = "../../tests/unit/exec/git_tests.rs"]
mod tests;
