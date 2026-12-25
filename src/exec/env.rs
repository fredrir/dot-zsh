//! What a process dot-zsh starts sees of the caller's environment.

use std::collections::BTreeMap;
use std::ffi::OsString;

use crate::eval::expand::{Env, Var};
use crate::eval::state::State;

pub(crate) type Vars = BTreeMap<OsString, OsString>;

const LOGIN: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "TERM",
    "TERMINFO",
    "TERMINFO_DIRS",
    "COLORTERM",
    "LANG",
    "TZ",
    "__CF_USER_TEXT_ENCODING",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
];

const TERMINAL: &[&str] = &[
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "LC_TERMINAL",
    "LC_TERMINAL_VERSION",
];

const SESSION: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
    "SSH_CONNECTION",
    "SSH_CLIENT",
    "SSH_TTY",
];

pub(crate) fn login(name: &str) -> bool {
    !terminal(name) && (LOGIN.contains(&name) || name.starts_with("LC_"))
}

pub(crate) fn terminal(name: &str) -> bool {
    TERMINAL.contains(&name)
}

pub(crate) fn session(name: &str) -> bool {
    SESSION.contains(&name)
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Inherited {
    login: Vars,
    path: Option<OsString>,
}

impl Inherited {
    pub(crate) fn new(caller: &Vars) -> Self {
        Self {
            login: caller
                .iter()
                .filter(|(name, _)| login(&name.to_string_lossy()))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            path: caller.get(&OsString::from("PATH")).cloned(),
        }
    }

    pub(crate) fn zsh(&self) -> Vars {
        self.login.clone()
    }

    pub(crate) fn command(&self, state: &State) -> Vars {
        let mut env = self.login.clone();
        env.extend(self.path.iter().map(|path| ("PATH".into(), path.clone())));
        let names: Vec<String> = env
            .keys()
            .map(|name| name.to_string_lossy().into_owned())
            .chain(state.exported().map(str::to_string))
            .collect();
        for name in names {
            let value = match name.as_str() {
                "PATH" => state.followed_path().map_or(Var::Unknown, Var::Scalar),
                _ => state.var(&name),
            };
            match value {
                Var::Scalar(value) => {
                    env.insert(name.into(), value.into());
                }
                Var::Unset => {
                    env.remove(&OsString::from(name));
                }
                Var::Unknown | Var::Array(_) => {}
            }
        }
        env
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/env_tests.rs"]
mod tests;
