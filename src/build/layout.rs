use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::Environment;
use crate::compile::completions::Completions;
use crate::compile::defer::Deferral;
use crate::compile::{Compiler, Ownership, Settings};
use crate::config::{self, Config, Paths};
use crate::diag::{Action, Error, IoContext, Result, ZshError};
use crate::eval::expand::{Env, Var};
use crate::eval::state::State;
use crate::exec::cache::{self, Cache};
use crate::exec::fold::Folder;
use crate::exec::{observe, probe, process, shell};

const LOCATIONS: [&str; 3] = ["HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"];

const ZDOTDIR: &str = "print -rn -- $'\\0'\"${ZDOTDIR:-$HOME}\"";

pub(crate) struct Layout {
    pub config: Config,
    pub paths: Paths,
    pub output: PathBuf,
    pub targets: Vec<Target>,
    pub system_dir: PathBuf,
    pub helpers: Option<PathBuf>,
    pub fallback: BTreeMap<String, Option<String>>,
    pub zdotdir: Option<PathBuf>,
    /// The build cache as reading `~/.zshenv` left it, so that the build
    /// keeps what that used.
    pub cache: Option<Cache>,
}

pub(crate) struct Target {
    pub name: String,
    pub entry: PathBuf,
    pub bundle: PathBuf,
    pub guard: PathBuf,
    pub origins: PathBuf,
    pub completions: PathBuf,
    pub env: Vec<PathBuf>,
    pub system: Option<System>,
}

pub(crate) struct System {
    pub profile: Option<PathBuf>,
}

impl Layout {
    pub(crate) fn load(named: Option<&Path>, environment: &Environment) -> Result<Self> {
        let (config, paths, output) = locate(named, environment)?;
        let mut layout = Self {
            helpers: environment.data_dir().map(|dir| dir.join("helpers.zsh")),
            fallback: environment.ambient(&LOCATIONS.map(String::from)),
            system_dir: paths.path(&config.system.dir)?,
            targets: Vec::new(),
            zdotdir: None,
            cache: None,
            config,
            paths,
            output,
        };
        layout.zdotdir = layout.read_zdotdir(environment)?;
        layout.targets = layout
            .config
            .targets
            .iter()
            .map(|configured| layout.target(configured, environment))
            .collect::<Result<_>>()?;
        Ok(layout)
    }

    fn read_zdotdir(&mut self, environment: &Environment) -> Result<Option<PathBuf>> {
        if let Some(dir) = environment.var_os("ZDOTDIR").filter(|dir| !dir.is_empty()) {
            return Ok(Some(PathBuf::from(dir)));
        }
        let Some(home) = environment.home() else {
            return Ok(None);
        };
        let zshenv = home.join(".zshenv");
        if !observe::exists(&zshenv) {
            return Ok(Some(home));
        }
        Ok(Some(match self.assigned(&zshenv, environment)? {
            Var::Unset => home,
            Var::Scalar(dir) if dir.is_empty() => home,
            Var::Scalar(dir) => PathBuf::from(dir),
            Var::Unknown | Var::Array(_) => ask_zsh(environment, &self.config.ambient, &zshenv)?,
        }))
    }

    fn assigned(&mut self, zshenv: &Path, environment: &Environment) -> Result<Var> {
        let config = &self.config;
        let mut ambient = environment.ambient(&config.ambient);
        ambient.insert("ZDOTDIR".to_string(), None);
        let cache = Cache::load(self.output.join(cache::FILE));
        let mut compiler = Compiler::new(Settings {
            ownership: Ownership::new(None, &[]),
            state: State::new(ambient, environment.host()?, environment.path()),
            folder: Folder::new(
                config.fold_commands(),
                Duration::from_millis(config.fold.timeout_ms),
                cache,
                environment.inherited(),
            ),
            path_helper_root: config.system.path_helper_root.clone(),
            zsh: None,
            deferral: Deferral::default(),
            completions: Completions::default(),
            build_path: environment.path(),
            helpers: self.helpers.clone(),
            fallback: self.fallback.clone(),
        });
        if compiler.analyze(zshenv).is_err() {
            observe::volatile();
            return Ok(Var::Unknown);
        }
        Ok(compiler
            .finish(String::new())
            .map_or(Var::Unknown, |output| {
                self.cache = Some(output.cache);
                output.state.var("ZDOTDIR")
            }))
    }

    fn target(&self, target: &config::Target, environment: &Environment) -> Result<Target> {
        let paths = &self.paths;
        let entry = match &target.source {
            Some(source) => paths.path(source)?,
            None => self.zdotdir.as_ref().ok_or(Error::NoHome)?.join(".zshrc"),
        };
        let env = match &target.env {
            Some(env) => env
                .iter()
                .map(|env| paths.path(env))
                .collect::<Result<_>>()?,
            None => [environment.home(), self.zdotdir.clone()]
                .into_iter()
                .flatten()
                .map(|dir| dir.join(".zshenv"))
                .find(|env| observe::exists(env))
                .into_iter()
                .collect(),
        };
        let profile = match &target.profile {
            Some(profile) => Some(paths.path(profile)?),
            None => None,
        };
        let bundle = self.output.join(format!("{}.zsh", target.name));
        let sidecar = |suffix: &str| bundle.with_file_name(format!("{}.{suffix}", target.name));
        Ok(Target {
            name: target.name.clone(),
            entry,
            guard: sidecar("rcs.zsh"),
            origins: sidecar("origins"),
            completions: sidecar("completions"),
            env,
            system: target.system.then_some(System { profile }),
            bundle,
        })
    }
}

pub(crate) fn ownership(paths: &Paths, targets: &[Target]) -> Ownership {
    let files: Vec<PathBuf> = targets
        .iter()
        .flat_map(|target| {
            let profile = target
                .system
                .as_ref()
                .and_then(|system| system.profile.clone());
            [target.entry.clone()]
                .into_iter()
                .chain(target.env.iter().cloned())
                .chain(profile)
        })
        .collect();
    Ownership::new(paths.dir(), &files)
}

/// The directory a build with this config writes to.
pub(crate) fn output(named: Option<&Path>, environment: &Environment) -> Result<PathBuf> {
    locate(named, environment).map(|(_, _, output)| output)
}

fn locate(named: Option<&Path>, environment: &Environment) -> Result<(Config, Paths, PathBuf)> {
    let file = match named {
        Some(file) => Some(file.to_path_buf()),
        None => environment
            .config_file()
            .filter(|file| observe::exists(file)),
    };
    let (config, dir) = match &file {
        Some(file) => (Config::load(file)?, directory(file)?),
        None => (Config::default(), None),
    };
    let paths = Paths::new(dir, environment.home());
    let output = match &config.output {
        Some(output) => paths.path(output)?,
        None => environment.cache_dir().ok_or(Error::NoHome)?,
    };
    Ok((config, paths, output))
}

fn directory(file: &Path) -> Result<Option<PathBuf>> {
    let file = observe::absolute(file).context(Action::Read, file)?;
    Ok(file.parent().map(Path::to_path_buf))
}

fn ask_zsh(environment: &Environment, ambient: &[String], zshenv: &Path) -> Result<PathBuf> {
    let search = State::new(BTreeMap::new(), String::new(), environment.path());
    let zsh = probe::shell(environment.shell(), &search).ok_or(ZshError::NotFound)?;
    let mut command = Command::new(&zsh);
    command
        .args(["-c", ZDOTDIR])
        .env_clear()
        .envs(shell::environment(environment.vars(), ambient, &[]))
        .env_remove("ZDOTDIR")
        .stdin(Stdio::null());
    let captured = process::output(&mut command, probe::TIMEOUT).map_err(|source| Error::Run {
        command: format!("{} -c {ZDOTDIR}", zsh.display()),
        source,
    })?;
    let stdout = &captured.stdout;
    stdout
        .iter()
        .rposition(|byte| *byte == 0)
        .map(|start| PathBuf::from(OsStr::from_bytes(&stdout[start + 1..])))
        .filter(|dir| !dir.as_os_str().is_empty())
        .ok_or_else(|| Error::ZdotdirUnknown(zshenv.to_path_buf()))
}
