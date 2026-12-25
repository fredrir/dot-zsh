use std::path::PathBuf;

use super::compile::Compiled;
use super::plan::Target;
use crate::compile::completions::Completions;
use crate::compile::regenerate::Generated;
use crate::diag::{Diagnostics, Result};
use crate::emit;
use crate::emit::compdump::Place;
use crate::eval::expand::{Env, Var};
use crate::exec::cache::Cache;

pub(super) struct Artifacts {
    pub bundle: File,
    pub origins: File,
    pub guard: Guard,
    pub completions: Completions,
    pub generated: Vec<Generated>,
    pub omz: Option<PathBuf>,
    pub dumps: Vec<Place>,
}

pub(super) struct File {
    pub path: PathBuf,
    pub text: String,
}

pub(super) enum Guard {
    Write { file: File, sources: Vec<PathBuf> },
    Remove(PathBuf),
}

pub(super) struct Report {
    pub cache: Cache,
    pub diagnostics: Diagnostics,
    pub inlined: usize,
    pub folded: usize,
    pub deferred: usize,
    pub system: Option<bool>,
}

pub(super) fn render(target: &Target, compiled: Compiled) -> Result<(Artifacts, Report)> {
    let bundle = File {
        path: target.bundle.clone(),
        text: compiled.bundle(target)?,
    };
    let output = compiled.output;
    let guard = compiled
        .guard
        .unwrap_or_else(|| Guard::Remove(target.guard.clone()));
    let omz = match output.state.var("ZSH") {
        Var::Scalar(omz) => Some(PathBuf::from(omz)),
        _ => None,
    };
    let artifacts = Artifacts {
        bundle,
        origins: File {
            path: target.origins.clone(),
            text: emit::origins(&output.origins),
        },
        guard,
        completions: output.completions,
        generated: output.generated,
        omz,
        dumps: output.dumps,
    };
    let report = Report {
        cache: output.cache,
        diagnostics: output.diagnostics,
        inlined: output.inlined,
        folded: output.folded,
        deferred: output.deferred,
        system: compiled.system,
    };
    Ok((artifacts, report))
}
