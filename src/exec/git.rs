//! Commits read straight from a git directory, without running git.

use std::path::{Path, PathBuf};

use super::observe;

pub(crate) fn dir(path: &Path) -> Option<PathBuf> {
    let git = path
        .ancestors()
        .map(|dir| dir.join(".git"))
        .find(|git| observe::is_present(git))?;
    match observe::is_dir(&git) {
        true => Some(git),
        false => linked(&git),
    }
}

fn linked(file: &Path) -> Option<PathBuf> {
    let text = observe::read_to_string(file).ok()?;
    let target = text.lines().next()?.strip_prefix("gitdir: ")?.trim_end();
    let git = file.parent()?.join(target);
    (!target.is_empty() && observe::is_dir(&git)).then_some(git)
}

pub(crate) fn revision(git: &Path) -> Option<String> {
    let head = observe::read_to_string(&git.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(reference) = head.strip_prefix("ref: ") else {
        return Some(head.to_string());
    };
    let common = observe::read_to_string(&git.join("commondir"))
        .map_or_else(|_| git.to_path_buf(), |dir| git.join(dir.trim_end()));
    for dir in [git, &common] {
        if let Ok(commit) = observe::read_to_string(&dir.join(reference)) {
            return Some(commit.trim().to_string());
        }
    }
    observe::read_to_string(&common.join("packed-refs"))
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
