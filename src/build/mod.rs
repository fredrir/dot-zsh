mod artifacts;
mod bind;
mod compile;
mod environment;
mod layout;
mod manifest;
mod plan;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::diag::Result;
use crate::emit;
use crate::emit::compdump::Place;
use crate::exec::observe;
pub(crate) use environment::Environment;
pub(crate) use layout::Layout;
use plan::Plan;
use write::Writer;

pub struct Options {
    pub config: Option<PathBuf>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Built {
    pub name: String,
    pub path: PathBuf,
    pub changed: bool,
    pub inlined: usize,
    pub folded: usize,
    pub deferred: usize,
    pub warnings: Vec<String>,
    pub skipped: Vec<String>,
    pub system: Option<bool>,
    pub refreshed: Vec<PathBuf>,
}

impl Built {
    fn unchanged(&self) -> Self {
        Self {
            changed: false,
            refreshed: Vec::new(),
            ..self.clone()
        }
    }
}

pub(crate) struct Ran {
    pub built: Vec<Built>,
    pub dumps: Vec<Place>,
    settled: bool,
}

pub fn build(options: &Options) -> Result<Vec<Built>> {
    let environment = Environment::capture();
    let config = options.config.as_deref();
    let known = layout::output(config, &environment).ok();
    if let Some(output) = &known {
        if let Some(ran) = manifest::current(output, config, &environment) {
            return Ok(ran.built);
        }
        if !options.dry_run {
            manifest::forget(output);
        }
    }
    let (ran, trace) = observe::record(|| {
        let layout = Layout::load(config, &environment)?;
        let output = layout.output.clone();
        run(&environment, layout, options.dry_run).map(|ran| (ran, output))
    });
    let (ran, output) = ran?;
    if ran.settled {
        manifest::save(&output, config, trace, &ran);
    }
    Ok(ran.built)
}

/// What a build would change, without writing it.
pub(crate) fn dry(environment: &Environment, config: Option<&Path>, layout: Layout) -> Result<Ran> {
    match manifest::current(&layout.output, config, environment) {
        Some(ran) => Ok(ran),
        None => run(environment, layout, true),
    }
}

// a build that wrote is followed by a check that writes nothing: what that
// check reads is what the next build would read
pub(crate) fn run(environment: &Environment, layout: Layout, dry_run: bool) -> Result<Ran> {
    let (plan, mut cache) = Plan::new(layout, environment)?;
    let mut writer = Writer::new(dry_run);
    let mut check = Writer::new(true);
    let mut settled = !dry_run;
    let mut built = Vec::new();
    let mut dumps = BTreeSet::new();
    for target in &plan.targets {
        let mut compiled = compile::compile(&plan, target, cache)?;
        bind::autosuggest(&plan, target, &mut compiled)?;
        let (artifacts, mut report) = artifacts::render(target, compiled)?;
        let notes = &mut report.diagnostics;
        let written = match dry_run {
            true => writer.target(&plan, &artifacts, notes)?,
            false => observe::aside(|| writer.target(&plan, &artifacts, notes))?,
        };
        settled = settled && !check.target(&plan, &artifacts, notes)?.changed;
        cache = report.cache;
        let (warnings, skipped) = report.diagnostics.into_parts();
        built.push(Built {
            name: target.name.clone(),
            path: artifacts.bundle.path,
            changed: written.changed,
            inlined: report.inlined,
            folded: report.folded,
            deferred: report.deferred,
            warnings: warnings.iter().map(ToString::to_string).collect(),
            skipped: skipped.iter().map(ToString::to_string).collect(),
            system: report.system,
            refreshed: written.refreshed,
        });
        dumps.extend(artifacts.dumps);
    }
    observe::aside(|| writer.helpers(plan.helpers.as_deref()))?;
    settled = settled && !check.helpers(plan.helpers.as_deref())?;
    observe::aside(|| writer.cache(&cache))?;
    Ok(Ran {
        built,
        dumps: dumps.into_iter().collect(),
        settled,
    })
}

pub fn origins(config: Option<&Path>) -> Result<BTreeMap<String, String>> {
    let layout = Layout::load(config, &Environment::capture())?;
    let mut origins = BTreeMap::new();
    for target in &layout.targets {
        if observe::is_file(&target.origins) {
            origins.extend(emit::read_origins(&target.origins)?);
        }
    }
    Ok(origins)
}

pub fn default_config() -> Option<PathBuf> {
    Environment::capture().config_file()
}
