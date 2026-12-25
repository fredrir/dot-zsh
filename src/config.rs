use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::diag::{Action, ConfigError, Error, IoContext, Result};
use crate::exec::observe;

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    pub output: Option<PathBuf>,
    pub ambient: Vec<String>,
    #[serde(rename = "target")]
    pub targets: Vec<Target>,
    pub fold: Fold,
    pub system: System,
    pub defer: Defer,
    pub verify: Verify,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            output: None,
            ambient: vec!["HOME".to_string(), "USER".to_string()],
            targets: vec![Target::default()],
            fold: Fold::default(),
            system: System::default(),
            defer: Defer::default(),
            verify: Verify::default(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Target {
    pub name: String,
    pub source: Option<PathBuf>,
    pub env: Option<Vec<PathBuf>>,
    pub profile: Option<PathBuf>,
    pub system: bool,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            name: "zshrc".to_string(),
            source: None,
            env: None,
            profile: None,
            system: false,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct System {
    #[serde(default = "default_global_dir")]
    pub dir: PathBuf,
    #[serde(default)]
    pub ambient: Vec<String>,
    #[serde(default)]
    pub path_helper_root: String,
}

impl Default for System {
    fn default() -> Self {
        Self {
            dir: default_global_dir(),
            ambient: Vec::new(),
            path_helper_root: String::new(),
        }
    }
}

fn default_global_dir() -> PathBuf {
    global_dir(
        cfg!(target_os = "macos"),
        observe::is_dir(Path::new("/etc/zsh")),
    )
}

fn global_dir(macos: bool, etc_zsh: bool) -> PathBuf {
    PathBuf::from(match macos || !etc_zsh {
        true => "/etc",
        false => "/etc/zsh",
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Fold {
    #[serde(default)]
    commands: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
}

impl Default for Fold {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            timeout_ms: default_timeout(),
        }
    }
}

fn default_timeout() -> u64 {
    5000
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Defer {
    #[serde(default)]
    pub compinit: bool,
    #[serde(default)]
    pub plugins: Vec<String>,
    #[serde(default)]
    pub evals: Vec<String>,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Verify {
    #[serde(default)]
    pub ignore: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
}

impl Verify {
    pub(crate) fn ignored(&self) -> Vec<glob::Pattern> {
        patterns(&self.ignore)
    }

    pub(crate) fn passed(&self) -> Vec<glob::Pattern> {
        patterns(&self.env)
    }
}

fn patterns(values: &[String]) -> Vec<glob::Pattern> {
    values
        .iter()
        .filter_map(|value| glob::Pattern::new(value).ok())
        .collect()
}

impl Config {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let text = observe::read_to_string(path).context(Action::Read, path)?;
        Self::parse(&text).map_err(|source| Error::Config {
            path: path.to_path_buf(),
            source,
        })
    }

    fn parse(text: &str) -> Result<Self, ConfigError> {
        let config: Config = toml::from_str(text)?;
        if let Some(target) = config
            .targets
            .iter()
            .find(|target| target.profile.is_some() && !target.system)
        {
            return Err(ConfigError::ProfileWithoutSystem(target.name.clone()));
        }
        if config.targets.iter().filter(|target| target.system).count() > 1 {
            return Err(ConfigError::SystemTargets);
        }
        if let Some(target) = config
            .targets
            .iter()
            .find(|target| !is_file_name(&target.name))
        {
            return Err(ConfigError::TargetName(target.name.clone()));
        }
        let mut names = BTreeSet::new();
        if let Some(target) = config
            .targets
            .iter()
            .find(|target| !names.insert(&target.name))
        {
            return Err(ConfigError::DuplicateTarget(target.name.clone()));
        }
        for command in &config.fold.commands {
            if command.split_whitespace().next().is_none() {
                return Err(ConfigError::EmptyFoldCommand);
            }
        }
        let (defer, verify) = (&config.defer, &config.verify);
        for (table, key, patterns) in [
            ("defer", "plugins", &defer.plugins),
            ("defer", "evals", &defer.evals),
            ("defer", "files", &defer.files),
            ("verify", "ignore", &verify.ignore),
            ("verify", "env", &verify.env),
        ] {
            for pattern in patterns {
                glob::Pattern::new(pattern).map_err(|source| ConfigError::Pattern {
                    table,
                    key,
                    pattern: pattern.clone(),
                    source,
                })?;
            }
        }
        Ok(config)
    }

    pub(crate) fn fold_commands(&self) -> Vec<Vec<String>> {
        self.fold
            .commands
            .iter()
            .map(|command| command.split_whitespace().map(str::to_string).collect())
            .collect()
    }
}

fn is_file_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\0'])
}

#[derive(Debug, Default)]
pub(crate) struct Paths {
    dir: Option<PathBuf>,
    home: Option<PathBuf>,
}

impl Paths {
    pub(crate) fn new(dir: Option<PathBuf>, home: Option<PathBuf>) -> Self {
        Self { dir, home }
    }

    pub(crate) fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    pub(crate) fn path(&self, path: &Path) -> Result<PathBuf> {
        let (base, rest) = self.split(path)?;
        Ok(base.map_or_else(|| rest.to_path_buf(), |base| base.join(rest)))
    }

    pub(crate) fn pattern(&self, pattern: &str) -> Result<String> {
        let (base, rest) = self.split(Path::new(pattern))?;
        Ok(match base {
            Some(base) => Path::new(&glob::Pattern::escape(&base.to_string_lossy()))
                .join(rest)
                .to_string_lossy()
                .into_owned(),
            None => pattern.to_string(),
        })
    }

    fn split<'a>(&'a self, path: &'a Path) -> Result<(Option<&'a Path>, &'a Path)> {
        match path.strip_prefix("~") {
            Ok(rest) => Ok((Some(self.home.as_deref().ok_or(Error::NoHome)?), rest)),
            Err(_) if path.is_absolute() => Ok((None, path)),
            Err(_) => Ok((self.dir.as_deref(), path)),
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/config_tests.rs"]
mod tests;
