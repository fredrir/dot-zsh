//! The environment a build started in. Each part a build reads is a question
//! it asked, so a later build can tell whether it would read the same.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::diag::{Error, Result};
use crate::eval::state::search_path;
use crate::exec::env::{self, Inherited, Vars};
use crate::exec::observe::{self, Digest, Question};

pub(crate) struct Environment {
    vars: Vars,
    host: nix::Result<String>,
}

impl Environment {
    #[expect(
        clippy::disallowed_methods,
        reason = "captured whole; each part read is recorded when it is read"
    )]
    pub(crate) fn capture() -> Self {
        Self::new(
            std::env::vars_os(),
            nix::unistd::gethostname().map(|name| name.to_string_lossy().into_owned()),
        )
    }

    pub(super) fn new(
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

    /// The answer to a question about the environment; `None` for any other.
    pub(crate) fn answer(&self, question: &Question) -> Option<u64> {
        match question {
            Question::Variable(name) => Some(self.variable(name)),
            Question::Login => Some(self.login()),
            Question::Host => Some(self.hostname()),
            _ => None,
        }
    }

    fn variable(&self, name: &str) -> u64 {
        match self.vars.get(OsStr::new(name)) {
            Some(value) => Digest::new(b'v').bytes(value.as_bytes()).finish(),
            None => 0,
        }
    }

    fn login(&self) -> u64 {
        self.vars
            .iter()
            .filter(|(name, _)| env::login(&name.to_string_lossy()))
            .fold(Digest::new(b'l'), |digest, (name, value)| {
                digest.bytes(name.as_bytes()).bytes(value.as_bytes())
            })
            .finish()
    }

    fn hostname(&self) -> u64 {
        match &self.host {
            Ok(host) => Digest::new(b'o').bytes(host.as_bytes()).finish(),
            Err(_) => 0,
        }
    }

    /// Every variable: more than a later build can be held to.
    pub(crate) fn vars(&self) -> &Vars {
        observe::volatile();
        &self.vars
    }

    pub(crate) fn inherited(&self) -> Inherited {
        observe::told(Question::Login, self.login());
        observe::told(
            Question::Variable("PATH".to_string()),
            self.variable("PATH"),
        );
        Inherited::new(&self.vars)
    }

    pub(super) fn var_os(&self, name: &str) -> Option<&OsStr> {
        observe::told(Question::Variable(name.to_string()), self.variable(name));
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
        observe::told(Question::Host, self.hostname());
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
