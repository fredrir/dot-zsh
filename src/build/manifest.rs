//! What the last build that left every output current asked of the world
//! outside it, and what it printed. While each question still has its answer,
//! a build prints the same lines and writes nothing, so it is skipped. The
//! record is written only by a build that found nothing left to change, by a
//! check after its last write, and is removed before a build writes anything.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Built, Environment};
use crate::diag::{Action, IoContext, Result};
use crate::exec;
use crate::exec::observe::{self, Question, Sig, Trace};

pub(super) const FILE: &str = "inputs.json";

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: String,
    program: (PathBuf, Sig),
    config: Option<PathBuf>,
    built: Vec<Built>,
    seen: Vec<(Question, u64)>,
}

/// What a build would print, when the record shows it would change nothing.
pub(super) fn current(
    output: &Path,
    config: Option<&Path>,
    environment: &Environment,
) -> Option<Vec<Built>> {
    let bytes = observe::read(&output.join(FILE)).ok()?;
    let manifest: Manifest = serde_json::from_slice(&bytes).ok()?;
    let same = manifest.version == VERSION
        && manifest.config.as_deref() == config
        && observe::program().as_ref() == Some(&manifest.program);
    let holds =
        || observe::changed(&manifest.seen, |question| environment.answer(question)).is_none();
    (same && holds()).then_some(manifest.built)
}

pub(super) fn forget(output: &Path) -> Result<()> {
    let path = output.join(FILE);
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        removed => removed.context(Action::Remove, &path),
    }
}

pub(super) fn save(
    output: &Path,
    config: Option<&Path>,
    trace: Trace,
    built: &[Built],
) -> Result<()> {
    let Some(program) = observe::program().filter(|_| !trace.volatile) else {
        return Ok(());
    };
    let manifest = Manifest {
        version: VERSION.to_string(),
        program,
        config: config.map(Path::to_path_buf),
        built: built.iter().map(Built::unchanged).collect(),
        seen: trace.seen.into_iter().collect(),
    };
    let Ok(text) = serde_json::to_vec(&manifest) else {
        return Ok(());
    };
    let path = output.join(FILE);
    let mut staged = exec::staging(&path, ".tmp")?;
    staged
        .as_file_mut()
        .write_all(&text)
        .context(Action::Write, &path)?;
    staged
        .persist(&path)
        .map_err(|error| error.error)
        .context(Action::Write, &path)?;
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/build/manifest_tests.rs"]
mod tests;
