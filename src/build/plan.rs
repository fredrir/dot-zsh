use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::Environment;
use crate::config::{self, Config};
use crate::diag::{Error, Result, ZshError};
use crate::eval::state::State;
use crate::exec::cache::{self, Cache};
use crate::exec::probe;

pub(super) struct Plan {
    pub root: PathBuf,
    pub config: Config,
    pub targets: Vec<Target>,
    pub ambient: BTreeMap<String, Option<String>>,
    pub system_ambient: BTreeMap<String, Option<String>>,
    pub host: String,
    pub path: Vec<PathBuf>,
    pub build_path: Vec<PathBuf>,
    pub zsh: Result<Zsh, ZshError>,
    zdotdir: Option<PathBuf>,
}

pub(super) struct Zsh {
    pub path: PathBuf,
    pub version: String,
}

pub(super) struct Target {
    pub name: String,
    pub source: PathBuf,
    pub entry: PathBuf,
    pub bundle: PathBuf,
    pub guard: PathBuf,
    pub origins: PathBuf,
    pub completions: PathBuf,
    pub env: Vec<PathBuf>,
    pub system: Option<System>,
}

pub(super) struct System {
    pub profile: Option<PathBuf>,
}

impl Plan {
    pub(super) fn new(root: &Path, environment: &Environment) -> Result<(Self, Cache)> {
        let config = Config::load(&root.join(config::RELATIVE_PATH))?;
        let ambient = environment.ambient(&config.ambient);
        let host = environment.host()?;
        let path = environment.path();
        let system_ambient = environment.ambient(&config.system.ambient);
        let mut cache = Cache::load(root.join(&config.output).join(cache::FILE));
        let search = State::new(BTreeMap::new(), host.clone(), path.clone());
        let zsh = probe::shell(environment.shell(), &search)
            .ok_or(ZshError::NotFound)
            .and_then(|zsh| {
                probe::shell_version(&zsh, &mut cache).map(|version| Zsh { path: zsh, version })
            });
        let targets = config
            .targets
            .iter()
            .map(|configured| target(root, &config, configured))
            .collect();
        let build_path =
            std::env::split_paths(environment.var_os("PATH").unwrap_or_default()).collect();
        let plan = Self {
            root: root.to_path_buf(),
            targets,
            ambient,
            system_ambient,
            host,
            path,
            build_path,
            zsh,
            zdotdir: environment.zdotdir(),
            config,
        };
        Ok((plan, cache))
    }

    pub(super) fn zdotdir(&self) -> Result<&Path> {
        self.zdotdir.as_deref().ok_or(Error::NoHome)
    }

    pub(super) fn shell_ambient(&self) -> Vec<String> {
        let mut ambient = self.config.ambient.clone();
        ambient.extend(self.config.system.ambient.iter().cloned());
        ambient
    }
}

fn target(root: &Path, config: &Config, target: &config::Target) -> Target {
    let bundle = root
        .join(&config.output)
        .join(format!("{}.zsh", target.name));
    let sidecar = |suffix: &str| bundle.with_file_name(format!("{}.{suffix}", target.name));
    Target {
        name: target.name.clone(),
        source: target.source.clone(),
        entry: root.join(&target.source),
        guard: sidecar("rcs.zsh"),
        origins: sidecar("origins"),
        completions: sidecar("completions"),
        env: target.env.iter().map(|env| root.join(env)).collect(),
        system: target.system.then(|| System {
            profile: target.profile.as_ref().map(|profile| root.join(profile)),
        }),
        bundle,
    }
}
