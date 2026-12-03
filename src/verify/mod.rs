//! `dot-zsh verify`: a login zsh from the bundle and one from the sources,
//! on a pty, compared once each has run its deferred queue after the first
//! prompt. Uses the bundle as built and runs no command line.

pub mod compare;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::build::{self, Environment, Layout};
use crate::diag::{Error, Result, ZshError};
use crate::emit::{compdump, wordcode};
use crate::eval::state::State;
use crate::exec::cache::Cache;
use crate::exec::probe;
use crate::exec::shell::{self, Launch, Startup};
use compare::{Difference, Dump, Expected};

const HOOK: &str = include_str!("../../assets/verify.zsh");

#[derive(Debug)]
pub struct Verified {
    pub stale: Vec<PathBuf>,
    pub differences: Vec<Difference>,
}

pub fn verify(config: Option<&Path>, direct: bool) -> Result<Verified> {
    let environment = Environment::capture();
    let layout = Layout::load(config, &environment)?;
    let bundles: Vec<PathBuf> = layout
        .targets
        .iter()
        .map(|target| target.bundle.clone())
        .collect();
    let completions: Vec<String> = layout
        .targets
        .iter()
        .map(|target| target.completions.to_string_lossy().into_owned())
        .collect();
    let mut ambient = layout.config.ambient.clone();
    ambient.extend(layout.config.system.ambient.iter().cloned());
    let passed = layout.config.verify.passed();
    let ignored = layout.config.verify.ignored();
    let zdotdir = layout.zdotdir.clone().ok_or(Error::NoHome)?;
    let system_dir = layout.system_dir.clone();
    let zsh = shell_path(&environment)?;
    let version = probe::shell_version(&zsh, &mut Cache::default(), &environment.inherited())?;
    for bundle in &bundles {
        let wordcode = wordcode::path(bundle);
        if !bundle.is_file() {
            return Err(Error::NotBuilt(bundle.clone()));
        }
        if !wordcode::current(bundle, &wordcode, &version) {
            return Err(Error::Stale(wordcode));
        }
    }
    let stale = build::run(&environment, layout, true)?
        .into_iter()
        .filter(|built| built.changed)
        .map(|built| built.path)
        .collect();
    let before = stamps(&bundles);
    let user_dump = compdump::current(&zdotdir);
    let scratch = tempfile::Builder::new()
        .prefix("dot-zsh-verify.")
        .tempdir()
        .map_err(Error::Scratch)?;
    let launch = Launch {
        zsh: &zsh,
        startup_dir: &zdotdir,
        system_dir: &system_dir,
        env: shell::environment(environment.vars(), &ambient, &passed),
        compdump: user_dump.as_deref(),
    };
    let sourced = bundles.first().filter(|_| direct).map(PathBuf::as_path);
    let bundled = Startup::Bundle(&completions, sourced);
    let expected = Expected {
        completions: completions.clone(),
        ignored,
    };
    let dump = |startup: &Startup| {
        shell::run(&launch, scratch.path(), startup, HOOK, shell::TIMEOUT).and_then(|dump| {
            Dump::parse(&dump).map_err(|source| Error::Dump {
                label: startup.label(),
                source,
            })
        })
    };
    let compare = |bundle_first: bool| -> Result<Vec<Difference>> {
        let (bundle, sources) = match bundle_first {
            true => (dump(&bundled)?, dump(&Startup::Sources)?),
            false => {
                let sources = dump(&Startup::Sources)?;
                (dump(&bundled)?, sources)
            }
        };
        if stamps(&bundles) != before {
            return Err(Error::ChangedWhileVerifying);
        }
        if !loaded(&bundle) {
            return Err(Error::BundleNotLoaded);
        }
        if loaded(&sources) {
            return Err(Error::BundleLoadedWhenSkipped);
        }
        Ok(compare::differences(&bundle, &sources, &expected))
    };
    let mut differences = compare(true)?;
    if !differences.is_empty() {
        let again = compare(false)?;
        differences.retain(|found| {
            again
                .iter()
                .any(|other| other.table == found.table && other.name == found.name)
        });
    }
    Ok(Verified { stale, differences })
}

fn loaded(dump: &Dump) -> bool {
    dump.function("_dot_zsh_whence").is_some()
}

pub(crate) fn shell_path(environment: &Environment) -> Result<PathBuf, ZshError> {
    let search = State::new(BTreeMap::new(), String::new(), environment.path());
    probe::shell(environment.shell(), &search).ok_or(ZshError::NotFound)
}

fn stamps(bundles: &[PathBuf]) -> Vec<Option<(SystemTime, u64)>> {
    bundles
        .iter()
        .flat_map(|bundle| [bundle.clone(), wordcode::path(bundle)])
        .map(|path| {
            let meta = std::fs::metadata(path).ok()?;
            Some((meta.modified().ok()?, meta.len()))
        })
        .collect()
}
