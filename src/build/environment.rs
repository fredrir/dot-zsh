use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::diag::{Error, Result};

pub(crate) struct Environment {
    vars: BTreeMap<OsString, OsString>,
    host: nix::Result<String>,
}

impl Environment {
    pub(crate) fn capture() -> Self {
        let mut vars = BTreeMap::new();
        for (name, value) in std::env::vars_os() {
            // getenv answers with the first of duplicate entries
            vars.entry(name).or_insert(value);
        }
        Self {
            vars,
            host: nix::unistd::gethostname().map(|name| name.to_string_lossy().into_owned()),
        }
    }

    pub(super) fn var_os(&self, name: &str) -> Option<&OsStr> {
        self.vars.get(OsStr::new(name)).map(OsString::as_os_str)
    }

    pub(super) fn ambient(&self, names: &[String]) -> BTreeMap<String, Option<String>> {
        names
            .iter()
            .map(|name| {
                let value = self
                    .var_os(name)
                    .and_then(OsStr::to_str)
                    .map(str::to_string);
                (name.clone(), value)
            })
            .collect()
    }

    pub(super) fn host(&self) -> Result<String> {
        self.host.clone().map_err(Error::Hostname)
    }

    pub(crate) fn path(&self) -> Vec<PathBuf> {
        self.var_os("PATH")
            .map(|path| std::env::split_paths(path).collect())
            .unwrap_or_default()
    }

    pub(crate) fn shell(&self) -> Option<&Path> {
        self.var_os("SHELL").map(Path::new)
    }

    pub(super) fn zdotdir(&self) -> Option<PathBuf> {
        self.var_os("ZDOTDIR")
            .or_else(|| self.var_os("HOME"))
            .map(PathBuf::from)
    }

    pub(super) fn default_root(&self) -> Option<PathBuf> {
        self.var_os("DOTFILES").map(PathBuf::from).or_else(|| {
            self.var_os("HOME")
                .map(|home| Path::new(home).join("dotfiles"))
        })
    }
}
