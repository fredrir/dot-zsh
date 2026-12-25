use std::path::{Path, PathBuf};

use super::artifacts::{Artifacts, File, Guard};
use super::plan::{Plan, Zsh};
use crate::compile;
use crate::compile::regenerate::Generated;
use crate::diag::{Action, Diagnostic, Diagnostics, Error, IoContext, Result, ZshError};
use crate::emit::wordcode::Staged;
use crate::emit::{self, compdump, completions, wordcode};
use crate::exec;
use crate::exec::cache::Cache;
use crate::exec::env::Inherited;
use crate::exec::observe;

/// The writes of a build and, after each, a check that writes nothing. What
/// the check reads and notes is what the next build would, so a build is
/// settled when its checks found nothing left to change and noted what its
/// writes did.
pub(super) struct Passes {
    writer: Writer,
    check: Writer,
    settled: bool,
}

impl Passes {
    pub(super) fn new(dry_run: bool) -> Self {
        Self {
            writer: Writer::new(dry_run),
            check: Writer::new(true),
            settled: !dry_run,
        }
    }

    pub(super) fn settled(&self) -> bool {
        self.settled
    }

    pub(super) fn target(
        &mut self,
        plan: &Plan,
        artifacts: &Artifacts,
        notes: &mut Diagnostics,
    ) -> Result<Written> {
        if self.writer.dry_run {
            return self.writer.target(plan, artifacts, notes);
        }
        let mut wrote = Diagnostics::default();
        let written = observe::aside(|| self.writer.target(plan, artifacts, &mut wrote))?;
        let (warnings, skipped) = wrote.into_parts();
        if self.settled {
            let mut checked = Diagnostics::default();
            let left = self.check.target(plan, artifacts, &mut checked)?.changed;
            let (again, skipped_again) = checked.into_parts();
            let same =
                texts(&again) == texts(&warnings) && texts(&skipped_again) == texts(&skipped);
            self.settled = !left && same;
        }
        for note in warnings {
            notes.warn(note);
        }
        for note in skipped {
            notes.skip(note);
        }
        Ok(written)
    }

    pub(super) fn helpers(&mut self, path: Option<&Path>) -> Result<()> {
        observe::aside(|| self.writer.helpers(path))?;
        self.settled = self.settled && !self.check.helpers(path)?;
        Ok(())
    }

    pub(super) fn cache(&self, cache: &Cache) -> Result<()> {
        observe::aside(|| self.writer.cache(cache))
    }
}

fn texts(notes: &[Diagnostic]) -> Vec<String> {
    notes.iter().map(ToString::to_string).collect()
}

struct Writer {
    dry_run: bool,
    refreshed: Vec<PathBuf>,
}

pub(super) struct Written {
    pub changed: bool,
    pub refreshed: Vec<PathBuf>,
}

impl Writer {
    fn new(dry_run: bool) -> Self {
        Self {
            dry_run,
            refreshed: Vec::new(),
        }
    }

    fn target(
        &mut self,
        plan: &Plan,
        artifacts: &Artifacts,
        diagnostics: &mut Diagnostics,
    ) -> Result<Written> {
        let staged = self.staged(plan, &artifacts.bundle)?;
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
        changed |= match staged {
            Some(staged) => staged.install(&artifacts.bundle.path).map(|()| true)?,
            None => {
                let bundle = &artifacts.bundle.path;
                self.wordcode(&plan.zsh, bundle, &plan.inherited, diagnostics)?
            }
        };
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

    fn cache(&self, cache: &Cache) -> Result<()> {
        self.apply(|| cache.save().map(drop))
    }

    fn helpers(&self, path: Option<&Path>) -> Result<bool> {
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

    // wordcode for the bundle that is to be written, compiled aside where
    // there is a zsh to read it: a bundle zsh cannot parse stops the build
    // before any write
    fn staged(&self, plan: &Plan, bundle: &File) -> Result<Option<Staged>> {
        let Ok(zsh) = &plan.zsh else {
            return Ok(None);
        };
        if self.dry_run || !differs(&bundle.path, &bundle.text) {
            return Ok(None);
        }
        wordcode::stage(&zsh.path, &bundle.path, &bundle.text, &plan.inherited.zsh())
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
    ) -> Result<bool> {
        let compiled = match zsh {
            Err(error) => Err(Error::from(error.clone())),
            Ok(zsh) if wordcode::current(bundle, &wordcode::path(bundle), &zsh.version) => {
                return Ok(false);
            }
            Ok(_) if self.dry_run => return Ok(true),
            Ok(zsh) => wordcode::compile(&zsh.path, bundle, &inherited.zsh()),
        };
        match compiled {
            Ok(()) => Ok(true),
            Err(unparsed @ Error::BundleUnparsed { .. }) => Err(unparsed),
            Err(error) => {
                diagnostics.warn(Diagnostic::WordcodeLeft(error));
                Ok(false)
            }
        }
    }
}

fn differs(path: &Path, text: &str) -> bool {
    observe::read_to_string(path).map_or(true, |current| current != text)
}
