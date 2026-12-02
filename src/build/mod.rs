mod artifacts;
mod bind;
mod compile;
mod environment;
mod plan;
mod write;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::config::{self, Config};
use crate::diag::{Diagnostic, Result};
use crate::emit;
pub(crate) use environment::Environment;
use plan::Plan;
use write::Writer;

pub struct Options {
    pub root: PathBuf,
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
pub struct Built {
    pub name: String,
    pub path: PathBuf,
    pub changed: bool,
    pub inlined: usize,
    pub folded: usize,
    pub deferred: usize,
    pub warnings: Vec<Diagnostic>,
    pub skipped: Vec<Diagnostic>,
    pub system: Option<bool>,
    pub refreshed: Vec<PathBuf>,
}

pub fn build(options: &Options) -> Result<Vec<Built>> {
    run(&Environment::capture(), options)
}

pub(crate) fn run(environment: &Environment, options: &Options) -> Result<Vec<Built>> {
    let (plan, mut cache) = Plan::new(&options.root, environment)?;
    let writer = Writer::new(options.dry_run);
    let mut built = Vec::new();
    for target in &plan.targets {
        let mut compiled = compile::compile(&plan, target, cache)?;
        bind::autosuggest(&plan, target, &mut compiled, options.dry_run)?;
        let (artifacts, mut report) = artifacts::render(target, compiled)?;
        let written = writer.target(&plan, &artifacts, &mut report.diagnostics)?;
        cache = report.cache;
        let (warnings, skipped) = report.diagnostics.into_parts();
        built.push(Built {
            name: target.name.clone(),
            path: artifacts.bundle.path,
            changed: written.changed,
            inlined: report.inlined,
            folded: report.folded,
            deferred: report.deferred,
            warnings,
            skipped,
            system: report.system,
            refreshed: written.refreshed,
        });
    }
    writer.cache(&cache)?;
    Ok(built)
}

pub fn origins(root: &Path) -> Result<BTreeMap<String, String>> {
    let config = Config::load(&root.join(config::RELATIVE_PATH))?;
    let mut origins = BTreeMap::new();
    for target in &config.targets {
        let path = root
            .join(&config.output)
            .join(format!("{}.origins", target.name));
        if path.is_file() {
            origins.extend(emit::read_origins(&path)?);
        }
    }
    Ok(origins)
}

pub fn default_root() -> Option<PathBuf> {
    Environment::capture().default_root()
}
