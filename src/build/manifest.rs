//! What the last build that left every output current asked of the world
//! outside it, and what it printed. While each question still has its answer,
//! a build prints the same lines and writes nothing, so it is skipped. The
//! record is written only by a build that found nothing left to change, by a
//! check after its last write, and is removed before a build writes anything.
//!
//! The record only saves work, and the outputs it vouches for are among its
//! questions, so one that cannot be written or removed is no error.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Built, Environment, Ran};
use crate::emit::compdump::Place;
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
    dumps: Vec<Place>,
    seen: Vec<(Question, u64)>,
}

/// What a build would find, when the record shows it would change nothing.
pub(super) fn current(
    output: &Path,
    config: Option<&Path>,
    environment: &Environment,
) -> Option<Ran> {
    let bytes = observe::read(&output.join(FILE)).ok()?;
    let manifest: Manifest = serde_json::from_slice(&bytes).ok()?;
    let same = manifest.version == VERSION
        && manifest.config.as_deref() == config
        && observe::program().as_ref() == Some(&manifest.program);
    let holds =
        || observe::changed(&manifest.seen, |question| environment.answer(question)).is_none();
    (same && holds()).then_some(Ran {
        built: manifest.built,
        dumps: manifest.dumps,
        settled: true,
    })
}

pub(super) fn forget(output: &Path) {
    let _ = std::fs::remove_file(output.join(FILE));
}

pub(super) fn save(output: &Path, config: Option<&Path>, trace: Trace, ran: &Ran) {
    let Some(program) = observe::program().filter(|_| !trace.volatile) else {
        return;
    };
    let manifest = Manifest {
        version: VERSION.to_string(),
        program,
        config: config.map(Path::to_path_buf),
        built: ran.built.iter().map(Built::unchanged).collect(),
        dumps: ran.dumps.clone(),
        seen: trace.seen.into_iter().collect(),
    };
    let path = output.join(FILE);
    let (Ok(text), Ok(mut staged)) = (serde_json::to_vec(&manifest), exec::staging(&path, ".tmp"))
    else {
        return;
    };
    if staged.as_file_mut().write_all(&text).is_ok() {
        let _ = staged.persist(&path);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/build/manifest_tests.rs"]
mod tests;
