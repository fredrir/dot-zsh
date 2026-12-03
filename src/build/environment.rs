use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::diag::{Error, Result};
use crate::eval::state::search_path;
use crate::exec::env::{Inherited, Vars};

pub(crate) struct Environment {
    vars: Vars,
    host: nix::Result<String>,
}

impl Environment {
    pub(crate) fn capture() -> Self {
        Self::new(
            std::env::vars_os(),
            nix::unistd::gethostname().map(|name| name.to_string_lossy().into_owned()),
        )
    }

    fn new(
        entries: impl IntoIterator<Item = (OsString, OsString)>,
        host: nix::Result<String>,
    ) -> Self {
        let mut vars = BTreeMap::new();
        for (name, value) in entries {
            // getenv answers with the first of duplicate entries
            vars.entry(name).or_insert(value);
        }
        Self { vars, host }
    }

    pub(crate) fn vars(&self) -> &Vars {
        &self.vars
    }

    pub(crate) fn inherited(&self) -> Inherited {
        Inherited::new(&self.vars)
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
        self.var_os("PATH").map(search_path).unwrap_or_default()
    }

    pub(crate) fn shell(&self) -> Option<&Path> {
        self.var_os("SHELL").map(Path::new)
    }

    fn set(&self, name: &str) -> Option<PathBuf> {
        self.var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }

    pub(crate) fn home(&self) -> Option<PathBuf> {
        self.set("HOME")
    }

    pub(crate) fn config_file(&self) -> Option<PathBuf> {
        self.xdg("XDG_CONFIG_HOME", ".config")
            .map(|dir| dir.join("dot-zsh").join("config.toml"))
    }

    pub(super) fn cache_dir(&self) -> Option<PathBuf> {
        self.xdg("XDG_CACHE_HOME", ".cache")
            .map(|dir| dir.join("dot-zsh"))
    }

    pub(super) fn data_dir(&self) -> Option<PathBuf> {
        self.xdg("XDG_DATA_HOME", ".local/share")
            .map(|dir| dir.join("dot-zsh"))
    }

    fn xdg(&self, name: &str, fallback: &str) -> Option<PathBuf> {
        match self.set(name).filter(|dir| dir.is_absolute()) {
            Some(dir) => Some(dir),
            None => self.home().map(|home| home.join(fallback)),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/build/environment_tests.rs"]
mod tests;
