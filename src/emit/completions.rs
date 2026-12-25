use std::fs;
use std::path::PathBuf;

use crate::compile::completions::Completions;
use crate::diag::{Action, IoContext, Result};
use crate::exec::observe;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Written {
    pub changed: bool,
    pub bindings: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Changes<'a> {
    removed: Vec<PathBuf>,
    updated: Vec<(PathBuf, &'a str)>,
    bindings: bool,
}

impl Changes<'_> {
    pub(crate) fn written(&self) -> Written {
        Written {
            changed: !self.removed.is_empty() || !self.updated.is_empty(),
            bindings: self.bindings,
        }
    }

    pub(crate) fn apply(&self) -> Result<()> {
        for path in &self.removed {
            fs::remove_file(path).context(Action::Remove, path)?;
        }
        for (path, text) in &self.updated {
            crate::exec::write_atomic(path, text)?;
        }
        Ok(())
    }
}

impl Completions {
    pub(crate) fn changes(&self) -> Changes<'_> {
        let Some(dir) = self.dir() else {
            return Changes::default();
        };
        let existing: Vec<String> = match observe::read_dir(dir) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect(),
            Err(_) => Vec::new(),
        };
        let removed: Vec<PathBuf> = existing
            .iter()
            .filter(|name| !self.files().contains_key(*name))
            .map(|name| dir.join(name))
            .collect();
        let mut changes = Changes {
            bindings: !removed.is_empty(),
            removed,
            updated: Vec::new(),
        };
        for (name, text) in self.files() {
            let path = dir.join(name);
            let current = observe::read_to_string(&path).ok();
            if current.as_deref() == Some(text.as_str()) {
                continue;
            }
            changes.bindings |= rebinds(current.as_deref(), text);
            changes.updated.push((path, text));
        }
        changes
    }
}

pub(crate) fn rebinds(current: Option<&str>, text: &str) -> bool {
    current.is_none_or(|current| current.lines().next() != text.lines().next())
}

#[cfg(test)]
#[path = "../../tests/unit/emit/completions_tests.rs"]
mod tests;
