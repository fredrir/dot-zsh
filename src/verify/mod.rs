//! `dot-zsh verify`: a login zsh from the bundle and one from the sources,
//! on a pty, compared once each has run its deferred queue after the first
//! prompt. Uses the bundle as built and runs no command line.
//!
//! The shells compared start one after the other from one scratch directory,
//! so that its path is the same in both. Each side starts from a copy of the
//! user's completion dump, found where the build says the config keeps it. A
//! side's first start may write its dump and is then started again. The
//! sources' writes one when there is no dump to copy, or when the dump
//! copied was written with a `<target>.completions` directory in its search
//! path, which only the bundle adds; that start runs beside the bundle's
//! first, in a scratch directory of its own.

pub mod compare;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::build::{self, Environment, Layout};
use crate::diag::{Action, Error, IoContext, Result, ZshError};
use crate::emit::{compdump, wordcode};
use crate::eval::state::State;
use crate::exec::cache::{self, Cache};
use crate::exec::observe;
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
    let mut layout = Layout::load(config, &environment)?;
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
    let kept = layout.cache.take();
    let mut kept = kept.unwrap_or_else(|| Cache::load(layout.output.join(cache::FILE)));
    let version = probe::shell_version(&zsh, &mut kept, &environment.inherited())?;
    layout.cache = Some(kept);
    for bundle in &bundles {
        let wordcode = wordcode::path(bundle);
        if !observe::is_file(bundle) {
            return Err(Error::NotBuilt(bundle.clone()));
        }
        if !wordcode::current(bundle, &wordcode, &version) {
            return Err(Error::Stale(wordcode));
        }
    }
    let ran = build::dry(&environment, config, layout)?;
    let user_dump = compdump::current(&ran.dumps);
    let stale = ran
        .built
        .into_iter()
        .filter(|built| built.changed)
        .map(|built| built.path)
        .collect();
    let kept = observe::scratch("dot-zsh-verify-kept.").map_err(Error::Scratch)?;
    let (bundle_kept, sources_kept) = (kept.path().join("bundle"), kept.path().join("sources"));
    for dir in [&bundle_kept, &sources_kept] {
        std::fs::create_dir(dir).context(Action::Create, dir)?;
        if let Some(user) = &user_dump {
            shell::seed(user, dir)?;
        }
    }
    let env = shell::environment(environment.vars(), &ambient, &passed);
    let side = |kept| Launch {
        zsh: &zsh,
        startup_dir: &zdotdir,
        system_dir: &system_dir,
        env: env.clone(),
        compdump: user_dump.as_deref(),
        kept: Some(kept),
    };
    let sides = Sides {
        bundle: side(&bundle_kept),
        sources: side(&sources_kept),
        bundled: Startup::Bundle(
            &completions,
            bundles.first().filter(|_| direct).map(PathBuf::as_path),
        ),
        scratch: observe::scratch("dot-zsh-verify.").map_err(Error::Scratch)?,
        apart: user_dump
            .as_deref()
            .is_some_and(|dump| compdump::searches(dump, &completions)),
    };
    let expected = Expected {
        completions: completions.clone(),
        ignored,
    };
    let differences = sides.differences(&bundles, &expected)?;
    Ok(Verified { stale, differences })
}

struct Sides<'a> {
    bundle: Launch<'a>,
    sources: Launch<'a>,
    bundled: Startup<'a>,
    apart: bool,
    scratch: tempfile::TempDir,
}

impl Sides<'_> {
    fn differences(&self, bundles: &[PathBuf], expected: &Expected) -> Result<Vec<Difference>> {
        let before = stamps(bundles);
        let compare = |bundle_first: bool| -> Result<Vec<Difference>> {
            let (bundle, sources) = match bundle_first {
                true => (
                    self.bundle_beside_warming_sources()?,
                    self.settled(&self.sources, &Startup::Sources)?,
                ),
                false => {
                    let sources = self.settled(&self.sources, &Startup::Sources)?;
                    (self.settled(&self.bundle, &self.bundled)?, sources)
                }
            };
            if stamps(bundles) != before {
                return Err(Error::ChangedWhileVerifying);
            }
            if !loaded(&bundle) {
                return Err(Error::BundleNotLoaded);
            }
            if loaded(&sources) {
                return Err(Error::BundleLoadedWhenSkipped);
            }
            Ok(compare::differences(&bundle, &sources, expected))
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
        Ok(differences)
    }

    fn bundle_beside_warming_sources(&self) -> Result<Dump> {
        let unseeded = self.sources.kept.is_some_and(|kept| !holds_files(kept));
        let writes = self.apart || unseeded;
        std::thread::scope(|scope| {
            if writes {
                scope.spawn(|| observe::aside(|| warm(&self.sources, &Startup::Sources)));
            }
            self.settled(&self.bundle, &self.bundled)
        })
    }

    fn settled(&self, side: &Launch, startup: &Startup) -> Result<Dump> {
        let kept = side.kept.map(written).transpose()?;
        let first = self.dump(side, startup)?;
        match side.kept.map(written).transpose()? == kept {
            true => Ok(first),
            false => self.dump(side, startup),
        }
    }

    fn dump(&self, side: &Launch, startup: &Startup) -> Result<Dump> {
        let dump = shell::run(side, self.scratch.path(), startup, HOOK, shell::TIMEOUT)?;
        Dump::parse(&dump).map_err(|source| Error::Dump {
            label: startup.label(),
            source,
        })
    }
}

// what this start dumps is dropped, and so is its failure: the start that is
// compared fails the same way
fn warm(side: &Launch, startup: &Startup) {
    let Ok(scratch) = observe::scratch("dot-zsh-verify.") else {
        return;
    };
    let _ = shell::run(side, scratch.path(), startup, HOOK, shell::TIMEOUT);
}

fn holds_files(dir: &Path) -> bool {
    shell::files(dir).is_ok_and(|files| !files.is_empty())
}

type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let meta = observe::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn written(dir: &Path) -> Result<Vec<(PathBuf, Stamp)>> {
    Ok(shell::files(dir)?
        .into_iter()
        .map(|file| {
            let stamp = stamp(&file);
            (file, stamp)
        })
        .collect())
}

fn loaded(dump: &Dump) -> bool {
    dump.function("_dot_zsh_whence").is_some()
}

pub(crate) fn shell_path(environment: &Environment) -> Result<PathBuf, ZshError> {
    let search = State::new(BTreeMap::new(), String::new(), environment.path());
    probe::shell(environment.shell(), &search).ok_or(ZshError::NotFound)
}

fn stamps(bundles: &[PathBuf]) -> Vec<Stamp> {
    bundles
        .iter()
        .flat_map(|bundle| [bundle.clone(), wordcode::path(bundle)])
        .map(|path| stamp(&path))
        .collect()
}
