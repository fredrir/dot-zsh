//! Compiles one target. The compile first takes for granted what
//! `exec::ahead` describes; when that did not hold it is dropped, with every
//! question it asked, and the target is compiled again waiting for each answer.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use super::artifacts::{File, Guard};
use super::plan::{Plan, System, Target};
use crate::compile::completions::Completions;
use crate::compile::defer::Deferral;
use crate::compile::system::{Outcome, Startup, StartupAliases};
use crate::compile::{self, Compiler, Output, Settings};
use crate::diag::{Diagnostic, Result};
use crate::emit;
use crate::eval::state::State;
use crate::exec::cache::Cache;
use crate::exec::filenames;
use crate::exec::fold::Folder;
use crate::exec::observe;

pub(super) struct Compiled {
    pub output: Output,
    pub guard: Option<Guard>,
    pub system: Option<bool>,
}

enum Section {
    Compiled { text: String, guard: Guard },
    Kept,
}

impl Compiled {
    pub(super) fn bundle(&self, target: &Target) -> Result<String> {
        emit::bundle(
            &target.bundle,
            &target.entry,
            &target.origins,
            &self.output.constants,
            &self.output.helpers,
            &self.output.body,
        )
    }
}

pub(super) fn compile(plan: &Plan, target: &Target, cache: Cache) -> Result<Compiled> {
    let (again, taken) = (cache.again(), Rc::new(Cell::new(false)));
    let mut first = cache.clone();
    let ahead = observe::attempt(|| match once(plan, target, cache.ahead(&taken)) {
        Ok(compiled) => first.settle().then_some(Ok(compiled)),
        Err(error) if !taken.get() => Some(Err(error)),
        Err(_) => None,
    });
    match ahead {
        Some(compiled) => compiled,
        None => once(plan, target, again.knowing(Some(first))),
    }
}

fn once(plan: &Plan, target: &Target, cache: Cache) -> Result<Compiled> {
    let zsh = plan.zsh.as_ref().ok();
    let asked =
        zsh.map(|zsh| filenames::asking(&zsh.path, plan.inherited.zsh(), &plan.path, &cache));
    let mut compiler = Compiler::new(settings(plan, target, cache)?);
    let (section, text) = compiler.passes(|compiler| pass(compiler, plan, target))?;
    let system = section
        .as_ref()
        .map(|section| matches!(section, Section::Compiled { .. }));
    let guard = match section {
        Some(Section::Compiled { guard, .. }) => Some(guard),
        _ => None,
    };
    for pattern in asked.iter().flat_map(filenames::Asked::left) {
        compiler.report(Diagnostic::LocaleOrders(pattern), true);
    }
    let mut output = compiler.finish(text)?;
    place_completions(&mut output);
    Ok(Compiled {
        output,
        guard,
        system,
    })
}

// one pass over the target: its global startup files, then its own, as one text
fn pass(
    compiler: &mut Compiler,
    plan: &Plan,
    target: &Target,
) -> Result<(Option<Section>, String)> {
    let (section, aliases) = match &target.system {
        Some(system) => {
            let (section, aliases) = startup(compiler, plan, target, system)?;
            (Some(section), Some(aliases))
        }
        None => (None, None),
    };
    if let Some(aliases) = &aliases {
        compiler.apply_aliases(&aliases.zshenv);
    }
    for env in &target.env {
        compiler.analyze(env)?;
    }
    if let Some(aliases) = &aliases {
        compiler.apply_aliases(&aliases.rcs);
    }
    let body = compiler.root(&target.entry)?;
    let text = match &section {
        Some(Section::Compiled { text, .. }) => format!("{text}{body}"),
        _ => body,
    };
    Ok((section, text))
}

fn settings(plan: &Plan, target: &Target, cache: Cache) -> Result<Settings> {
    let config = &plan.config;
    Ok(Settings {
        ownership: plan.ownership(),
        state: plan.state(),
        folder: Folder::new(
            config.fold_commands(),
            Duration::from_millis(config.fold.timeout_ms),
            cache,
            plan.inherited.clone(),
        ),
        path_helper_root: config.system.path_helper_root.clone(),
        zsh: plan.zsh.as_ref().ok().map(|zsh| zsh.path.clone()),
        deferral: Deferral::new(&config.defer, &plan.paths)?,
        completions: Completions::new(target.completions.clone()),
        build_path: plan.path.clone(),
        helpers: plan.helpers.clone(),
        fallback: plan.fallback.clone(),
    })
}

fn startup(
    compiler: &mut Compiler,
    plan: &Plan,
    target: &Target,
    system: &System,
) -> Result<(Section, StartupAliases)> {
    let startup = Startup {
        dir: &plan.system_dir,
        link: plan.zdotdir()?.join(".zprofile"),
        profile: system.profile.clone(),
        env: &target.env,
    };
    let state = State::new(plan.system_ambient.clone(), plan.host.clone(), Vec::new());
    let aliases = compiler.startup_aliases(state.clone(), &startup);
    let mut state = state;
    aliases.zshenv.apply(&mut state);
    let section = section(compiler, state, &startup, target)?;
    Ok((section, aliases))
}

fn section(
    compiler: &mut Compiler,
    state: State,
    startup: &Startup,
    target: &Target,
) -> Result<Section> {
    Ok(match compiler.system(state, startup)? {
        Outcome::Compiled(compiled) => {
            let sources = compile::unique_paths(compiled.sources);
            let text = emit::guard(
                &target.guard,
                &target.bundle,
                &sources,
                compiled.profile.as_deref(),
            )?;
            let file = File {
                path: target.guard.clone(),
                text,
            };
            Section::Compiled {
                text: compiled.text,
                guard: Guard::Write { file, sources },
            }
        }
        Outcome::Empty => Section::Kept,
        Outcome::Kept {
            path,
            reason,
            fixable,
        } => {
            compiler.report(Diagnostic::GlobalRcsKept { path, reason }, fixable);
            Section::Kept
        }
    })
}

fn place_completions(output: &mut Output) {
    match output.completions.fpath() {
        Some(fpath) if output.completions.is_empty() => {
            output.body = output.body.replace(&fpath, "");
        }
        Some(fpath) if !output.body.contains(&fpath) => output.body.insert_str(0, &fpath),
        _ => {}
    }
}
