use std::path::{Path, PathBuf};

use super::artifacts::{Artifacts, File, Guard};
use super::plan::{Plan, Zsh};
use crate::compile;
use crate::compile::regenerate::Generated;
use crate::diag::{Action, Diagnostic, Diagnostics, Error, IoContext, Result, ZshError};
use crate::emit::{self, compdump, completions, wordcode};
use crate::exec;
use crate::exec::cache::Cache;
use crate::exec::env::Inherited;
use crate::exec::observe;

pub(super) struct Writer {
    dry_run: bool,
    refreshed: Vec<PathBuf>,
}

pub(super) struct Written {
    pub changed: bool,
    pub refreshed: Vec<PathBuf>,
}

impl Writer {
    pub(super) fn new(dry_run: bool) -> Self {
        Self {
            dry_run,
            refreshed: Vec::new(),
        }
    }

    pub(super) fn target(
        &mut self,
        plan: &Plan,
        artifacts: &Artifacts,
        diagnostics: &mut Diagnostics,
    ) -> Result<Written> {
        let completions = artifacts.completions.changes();
        self.apply(|| completions.apply())?;
        let completions = completions.written();
        let mut changed = completions.changed;
        let mut rebound: Vec<&Path> = artifacts
            .completions
            .dir()
            .filter(|_| completions.bindings)
            .into_iter()
            .collect();
        for file in &artifacts.generated {
            changed |= self.generated(file, &mut rebound)?;
        }
        if let Guard::Remove(path) = &artifacts.guard {
            changed |= self.remove(path)?;
        }
        changed |= self.bundle(&artifacts.bundle)?;
        changed |= self.wordcode(
            &plan.zsh,
            &artifacts.bundle.path,
            &plan.inherited,
            diagnostics,
        );
        changed |= self.sync(&artifacts.origins.path, &artifacts.origins.text)?;
        if let Guard::Write { file, sources } = &artifacts.guard {
            let stale = emit::guard_stale(&file.path, &file.text, sources);
            if stale {
                self.write(file)?;
            }
            changed |= stale;
        }
        let refresh = compdump::stale(
            &artifacts.dumps,
            &plan.host,
            artifacts.omz.as_deref(),
            &rebound,
        );
        self.apply(|| refresh.apply())?;
        let refreshed: Vec<PathBuf> = refresh
            .dumps()
            .iter()
            .filter(|dump| !self.refreshed.contains(dump))
            .cloned()
            .collect();
        self.refreshed.extend(refreshed.iter().cloned());
        changed |= !refreshed.is_empty();
        Ok(Written { changed, refreshed })
    }

    pub(super) fn cache(&self, cache: &Cache) -> Result<()> {
        self.apply(|| cache.save().map(drop))
    }

    pub(super) fn helpers(&self, path: Option<&Path>) -> Result<bool> {
        match path {
            Some(path) => self.sync(path, compile::HELPERS),
            None => Ok(false),
        }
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

    fn generated<'a>(&self, file: &'a Generated, rebound: &mut Vec<&'a Path>) -> Result<bool> {
        let current = observe::read_to_string(&file.path).ok();
        if current.as_deref() == Some(file.text.as_str()) {
            return Ok(false);
        }
        if completions::rebinds(current.as_deref(), &file.text) {
            rebound.extend(file.path.parent());
        }
        self.apply(|| exec::write_atomic(&file.path, &file.text))?;
        Ok(true)
    }

    fn bundle(&self, file: &File) -> Result<bool> {
        if !differs(&file.path, &file.text) {
            return Ok(false);
        }
        self.remove(&wordcode::path(&file.path))?;
        self.write(file)?;
        Ok(true)
    }

    fn remove(&self, path: &Path) -> Result<bool> {
        if !observe::is_present(path) {
            return Ok(false);
        }
        self.apply(|| std::fs::remove_file(path).context(Action::Remove, path))?;
        Ok(true)
    }

    fn wordcode(
        &self,
        zsh: &Result<Zsh, ZshError>,
        bundle: &Path,
        inherited: &Inherited,
        diagnostics: &mut Diagnostics,
    ) -> bool {
        let compiled = match zsh {
            Err(error) => Err(Error::from(error.clone())),
            Ok(zsh) if wordcode::current(bundle, &wordcode::path(bundle), &zsh.version) => {
                return false;
            }
            Ok(_) if self.dry_run => return true,
            Ok(zsh) => wordcode::compile(&zsh.path, bundle, &inherited.zsh()),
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
    observe::read_to_string(path).map_or(true, |current| current != text)
}
