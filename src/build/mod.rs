mod artifacts;
mod bind;
mod compile;
mod environment;
mod layout;
mod plan;
mod write;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::diag::{Diagnostic, Result};
use crate::emit;
pub(crate) use environment::Environment;
pub(crate) use layout::Layout;
use plan::Plan;
use write::Writer;

pub struct Options {
    pub config: Option<PathBuf>,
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
    let environment = Environment::capture();
    let layout = Layout::load(options.config.as_deref(), &environment)?;
    run(&environment, layout, options.dry_run)
}

pub(crate) fn run(environment: &Environment, layout: Layout, dry_run: bool) -> Result<Vec<Built>> {
    let (plan, mut cache) = Plan::new(layout, environment)?;
    let mut writer = Writer::new(dry_run);
    let mut built = Vec::new();
    for target in &plan.targets {
        let mut compiled = compile::compile(&plan, target, cache)?;
        bind::autosuggest(&plan, target, &mut compiled, dry_run)?;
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
    writer.helpers(plan.helpers.as_deref())?;
    writer.cache(&cache)?;
    Ok(built)
}

pub fn origins(config: Option<&Path>) -> Result<BTreeMap<String, String>> {
    let layout = Layout::load(config, &Environment::capture())?;
    let mut origins = BTreeMap::new();
    for target in &layout.targets {
        if target.origins.is_file() {
            origins.extend(emit::read_origins(&target.origins)?);
        }
    }
    Ok(origins)
}

pub fn default_config() -> Option<PathBuf> {
    Environment::capture().config_file()
}
