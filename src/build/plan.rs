use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::Environment;
use super::layout::{self, Layout};
pub(super) use super::layout::{System, Target};
use crate::compile::Ownership;
use crate::config::{Config, Paths};
use crate::diag::{Error, Result, ZshError};
use crate::eval::state::State;
use crate::exec::cache::{self, Cache};
use crate::exec::env::Inherited;
use crate::exec::probe;

// zsh reads its startup files from there, so it is as the build environment has it
const ZDOTDIR: &str = "ZDOTDIR";

pub(super) struct Plan {
    pub config: Config,
    pub paths: Paths,
    pub targets: Vec<Target>,
    pub system_dir: PathBuf,
    pub ambient: BTreeMap<String, Option<String>>,
    pub system_ambient: BTreeMap<String, Option<String>>,
    pub host: String,
    pub path: Vec<PathBuf>,
    pub inherited: Inherited,
    pub zsh: Result<Zsh, ZshError>,
    pub helpers: Option<PathBuf>,
    pub fallback: BTreeMap<String, Option<String>>,
    zdotdir: Option<PathBuf>,
}

pub(super) struct Zsh {
    pub path: PathBuf,
    pub version: String,
}

impl Plan {
    pub(super) fn new(layout: Layout, environment: &Environment) -> Result<(Self, Cache)> {
        let config = layout.config;
        let zdotdir = environment.ambient(&[ZDOTDIR.to_string()]);
        let mut ambient = zdotdir.clone();
        ambient.extend(environment.ambient(&config.ambient));
        let host = environment.host()?;
        let path = environment.path();
        let mut system_ambient = zdotdir;
        system_ambient.extend(environment.ambient(&config.system.ambient));
        let mut cache = layout
            .cache
            .unwrap_or_else(|| Cache::load(layout.output.join(cache::FILE)));
        let inherited = environment.inherited();
        let search = State::new(BTreeMap::new(), host.clone(), path.clone());
        let zsh = probe::shell(environment.shell(), &search)
            .ok_or(ZshError::NotFound)
            .and_then(|zsh| {
                probe::shell_version(&zsh, &mut cache, &inherited)
                    .map(|version| Zsh { path: zsh, version })
            });
        let plan = Self {
            paths: layout.paths,
            targets: layout.targets,
            system_dir: layout.system_dir,
            ambient,
            system_ambient,
            host,
            path,
            inherited,
            zsh,
            helpers: layout.helpers,
            fallback: layout.fallback,
            zdotdir: layout.zdotdir,
            config,
        };
        Ok((plan, cache))
    }

    pub(super) fn zdotdir(&self) -> Result<&Path> {
        self.zdotdir.as_deref().ok_or(Error::NoHome)
    }

    pub(super) fn ownership(&self) -> Ownership {
        layout::ownership(&self.paths, &self.targets)
    }

    pub(super) fn state(&self) -> State {
        State::new(self.ambient.clone(), self.host.clone(), self.path.clone())
    }
}
