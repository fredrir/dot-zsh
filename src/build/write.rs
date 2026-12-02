use std::path::{Path, PathBuf};

use super::artifacts::{Artifacts, File, Guard};
use super::plan::{Plan, Zsh};
use crate::diag::{Action, Diagnostic, Diagnostics, Error, IoContext, Result, ZshError};
use crate::emit::compdump;
use crate::emit::{self, wordcode};
use crate::exec;
use crate::exec::cache::Cache;

pub(super) struct Writer {
    dry_run: bool,
}

pub(super) struct Written {
    pub changed: bool,
    pub refreshed: Vec<PathBuf>,
}

impl Writer {
    pub(super) fn new(dry_run: bool) -> Self {
        Self { dry_run }
    }

    pub(super) fn target(
        &self,
        plan: &Plan,
        artifacts: &Artifacts,
        diagnostics: &mut Diagnostics,
    ) -> Result<Written> {
        let completions = artifacts.completions.changes();
        self.apply(|| completions.apply())?;
        let completions = completions.written();
        let mut regenerated = false;
        for file in &artifacts.generated {
            regenerated |= self.sync(&file.path, &file.text)?;
        }
        let mut changed = differs(&artifacts.bundle.path, &artifacts.bundle.text);
        if let Guard::Remove(path) = &artifacts.guard {
            changed |= self.remove(path)?;
        }
        if changed {
            self.write(&artifacts.bundle)?;
        }
        changed |= completions.changed || regenerated;
        changed |= self.wordcode(&plan.zsh, &artifacts.bundle.path, diagnostics);
        changed |= self.sync(&artifacts.origins.path, &artifacts.origins.text)?;
        if let Guard::Write { file, sources } = &artifacts.guard {
            let stale = emit::guard_stale(&file.path, &file.text, sources);
            if stale {
                self.write(file)?;
            }
            changed |= stale;
        }
        let rebound: Vec<&Path> = artifacts
            .completions
            .dir()
            .filter(|_| completions.bindings)
            .into_iter()
            .collect();
        let refresh = compdump::stale(
            plan.zdotdir()?,
            &plan.host,
            artifacts.omz.as_deref(),
            &rebound,
        );
        self.apply(|| refresh.apply())?;
        let refreshed = refresh.dumps().to_vec();
        changed |= !refreshed.is_empty();
        Ok(Written { changed, refreshed })
    }

    pub(super) fn cache(&self, cache: &Cache) -> Result<()> {
        self.apply(|| cache.save().map(drop))
    }

    fn apply(&self, change: impl FnOnce() -> Result<()>) -> Result<()> {
        match self.dry_run {
            true => Ok(()),
            false => change(),
        }
    }

    fn write(&self, file: &File) -> Result<()> {
        self.apply(|| exec::write_atomic(&file.path, &file.text))
    }

    fn sync(&self, path: &Path, text: &str) -> Result<bool> {
        let changed = differs(path, text);
        if changed {
            self.apply(|| exec::write_atomic(path, text))?;
        }
        Ok(changed)
    }

    fn remove(&self, path: &Path) -> Result<bool> {
        if path.symlink_metadata().is_err() {
            return Ok(false);
        }
        self.apply(|| std::fs::remove_file(path).context(Action::Remove, path))?;
        Ok(true)
    }

    fn wordcode(
        &self,
        zsh: &Result<Zsh, ZshError>,
        bundle: &Path,
        diagnostics: &mut Diagnostics,
    ) -> bool {
        let compiled = match zsh {
            Err(error) => Err(Error::from(error.clone())),
            Ok(zsh) if wordcode::current(bundle, &wordcode::path(bundle), &zsh.version) => {
                return false;
            }
            Ok(_) if self.dry_run => return true,
            Ok(zsh) => wordcode::compile(&zsh.path, bundle),
        };
        match compiled {
            Ok(()) => true,
            Err(error) => {
                diagnostics.warn(Diagnostic::WordcodeLeft(error));
                false
            }
        }
    }
}

fn differs(path: &Path, text: &str) -> bool {
    std::fs::read_to_string(path).map_or(true, |current| current != text)
}
