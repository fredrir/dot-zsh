//! The search path as far as the build knows it: the places zsh looks for a
//! command, in order.
//!
//! A place is a directory compiled code named, or what the shell started
//! with. The build does not know what a shell starts with: it runs with a
//! search path of its own, and a fresh shell has another. It follows its own
//! for where a command is, and never for what `$path` or `$PATH` hold, so a
//! test of whether a directory is on the path yet is not decided from the
//! shell `dot-zsh` happened to run in.
//!
//! A place can be one only some of the paths through the code put there:
//! `(( ${path[(I)$dir]} )) || path=($dir $path)` leaves `$dir` in front on one
//! path and nothing on the other. Where such paths join the build keeps both
//! as one list with that place marked, and a command is found only when every
//! way of taking the marked places finds the same file.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::expand::Var;
use super::shared::Shared;

const MARK: char = '\u{2}';
// beyond this many places that only some paths put there the build knows nothing
const MAYBE: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Dir(PathBuf),
    Start,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    place: Place,
    sure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Search {
    entries: Shared<Vec<Entry>>,
    start: Shared<Vec<PathBuf>>,
}

/// What a directory holds for a name: nothing, an answer, or something the
/// build cannot tell which.
pub(crate) enum Held<T> {
    Nothing,
    Answer(T),
    Unsure,
}

impl Search {
    /// The search path a shell starts with, which the build follows as its own.
    pub(crate) fn started(own: Vec<PathBuf>) -> Self {
        let start = Entry {
            place: Place::Start,
            sure: true,
        };
        Self {
            entries: vec![start].into(),
            start: own.into(),
        }
    }

    /// The search path compiled code assigned whole.
    pub(crate) fn whole(value: &Var) -> Option<Self> {
        let dirs: Vec<PathBuf> = match value {
            Var::Scalar(value) if value.is_empty() => Vec::new(),
            Var::Scalar(value) => std::env::split_paths(value).collect(),
            Var::Array(values) => values.iter().map(PathBuf::from).collect(),
            Var::Unknown | Var::Unset => return None,
        };
        Some(Self {
            entries: dirs.into_iter().map(Entry::dir).collect(),
            start: Shared::default(),
        })
    }

    /// What `path` or `PATH` expands to: known once every place is a
    /// directory compiled code put there on every path.
    pub(crate) fn value(&self, name: &str) -> Var {
        let dirs: Option<Vec<String>> = self
            .entries
            .iter()
            .map(|entry| match &entry.place {
                Place::Dir(dir) if entry.sure => Some(dir.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        match dirs {
            Some(dirs) if name == "path" => Var::Array(dirs),
            Some(dirs) => std::env::join_paths(&dirs).map_or(Var::Unknown, |joined| {
                Var::Scalar(joined.to_string_lossy().into_owned())
            }),
            None => Var::Unknown,
        }
    }

    /// `PATH` for a command the build runs: the directories it follows, when
    /// every path through the code leaves the same ones.
    pub(crate) fn followed(&self) -> Option<String> {
        let dirs = self.dirs();
        let sure = dirs.iter().all(|(_, sure)| *sure);
        let mut seen = BTreeSet::new();
        let dirs = dirs
            .iter()
            .map(|(dir, _)| *dir)
            .filter(|dir| seen.insert(*dir));
        let joined = std::env::join_paths(dirs).ok()?;
        sure.then(|| joined.to_string_lossy().into_owned())
    }

    fn dirs(&self) -> Vec<(&Path, bool)> {
        let mut dirs = Vec::new();
        for entry in &*self.entries {
            match &entry.place {
                Place::Dir(dir) => dirs.push((dir.as_path(), entry.sure)),
                Place::Start => {
                    let started = self.start.iter();
                    dirs.extend(started.map(|dir| (dir.as_path(), entry.sure)));
                }
            }
        }
        dirs
    }

    /// What the first directory that holds something holds, when that is the
    /// same whichever of the places only some paths put there are there.
    /// `Some(None)`: no directory holds anything.
    #[allow(clippy::option_option)]
    pub(crate) fn first<T: PartialEq>(&self, held: impl Fn(&Path) -> Held<T>) -> Option<Option<T>> {
        let mut found: Option<T> = None;
        for (dir, sure) in self.dirs() {
            let answer = match held(dir) {
                Held::Nothing => continue,
                Held::Unsure => return None,
                Held::Answer(answer) => answer,
            };
            if found.as_ref().is_some_and(|earlier| *earlier != answer) {
                return None;
            }
            if sure {
                return Some(Some(answer));
            }
            found = Some(answer);
        }
        match found {
            Some(_) => None,
            None => Some(None),
        }
    }

    /// The places in front of what the shell starts with: all of them when
    /// compiled code assigned the path whole.
    pub(crate) fn ahead(&self) -> Self {
        let started = |entry: &&Entry| entry.place != Place::Start;
        Self {
            entries: self.entries.iter().take_while(started).cloned().collect(),
            start: Shared::default(),
        }
    }

    /// The directories put in front, each once.
    pub(crate) fn prepend(&mut self, dirs: &[PathBuf]) {
        let mut seen = BTreeSet::new();
        let mut next: Vec<Entry> = dirs.iter().cloned().map(Entry::dir).collect();
        next.extend(self.entries.iter().cloned());
        next.retain(|entry| match &entry.place {
            Place::Dir(dir) if entry.sure => seen.insert(dir.clone()),
            _ => true,
        });
        if *self.entries != next {
            self.entries = next.into();
        }
    }

    /// The search path where two paths through the code join: the places of
    /// both in the order each has them, and a place only one has marked.
    pub(crate) fn join(&self, other: &Self) -> Option<Self> {
        if self == other {
            return Some(self.clone());
        }
        let start = match (self.start.is_empty(), other.start.is_empty()) {
            (false, false) if self.start != other.start => return None,
            (true, _) => other.start.clone(),
            _ => self.start.clone(),
        };
        let entries = joined(&self.entries, &other.entries);
        let maybe = entries.iter().filter(|entry| !entry.sure).count();
        (maybe <= MAYBE).then(|| Self {
            entries: entries.into(),
            start,
        })
    }

    /// `path` or `PATH` with a mark standing for each place, for expanding a
    /// value that names the search path it replaces.
    pub(crate) fn marked(&self, name: &str) -> Var {
        let marks: Vec<String> = (0..self.entries.len()).map(mark).collect();
        match name {
            "path" => Var::Array(marks),
            _ => Var::Scalar(marks.join(":")),
        }
    }

    /// The search path a value expanded from `marked` makes: its marks are
    /// the places they stood for, and anything else a directory.
    pub(crate) fn assigned(&self, value: &Var) -> Option<Self> {
        let words: Vec<&str> = match value {
            Var::Scalar(value) if value.is_empty() => Vec::new(),
            Var::Scalar(value) => value.split(':').collect(),
            Var::Array(values) => values.iter().map(String::as_str).collect(),
            Var::Unknown | Var::Unset => return None,
        };
        let entries: Option<Vec<Entry>> = words.into_iter().map(|word| self.entry(word)).collect();
        Some(Self {
            entries: entries?.into(),
            start: self.start.clone(),
        })
    }

    fn entry(&self, word: &str) -> Option<Entry> {
        if !word.contains(MARK) {
            return Some(Entry::dir(PathBuf::from(word)));
        }
        let index: usize = word.strip_prefix(MARK)?.strip_suffix(MARK)?.parse().ok()?;
        self.entries.get(index).cloned()
    }
}

impl Entry {
    fn dir(dir: PathBuf) -> Self {
        Self {
            place: Place::Dir(dir),
            sure: true,
        }
    }
}

fn mark(index: usize) -> String {
    format!("{MARK}{index}{MARK}")
}

// the longest run of places both hold in the same order stays; what only one
// side holds between them is marked
fn joined(left: &[Entry], right: &[Entry]) -> Vec<Entry> {
    let mut common = vec![vec![0_usize; right.len() + 1]; left.len() + 1];
    for (i, mine) in left.iter().enumerate().rev() {
        for (j, theirs) in right.iter().enumerate().rev() {
            common[i][j] = match mine.place == theirs.place {
                true => common[i + 1][j + 1] + 1,
                false => common[i + 1][j].max(common[i][j + 1]),
            };
        }
    }
    let unsure = |entry: &Entry| Entry {
        sure: false,
        ..entry.clone()
    };
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < left.len() && j < right.len() {
        if left[i].place == right[j].place {
            out.push(Entry {
                sure: left[i].sure && right[j].sure,
                ..left[i].clone()
            });
            (i, j) = (i + 1, j + 1);
        } else if common[i + 1][j] >= common[i][j + 1] {
            out.push(unsure(&left[i]));
            i += 1;
        } else {
            out.push(unsure(&right[j]));
            j += 1;
        }
    }
    out.extend(left[i..].iter().chain(&right[j..]).map(unsure));
    out
}

#[cfg(test)]
#[path = "../../tests/unit/eval/search_tests.rs"]
mod tests;
