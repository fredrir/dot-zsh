//! oh-my-zsh plugins that rewrite a completion file in the background on each
//! start, `$ZSH_CACHE_DIR/completions/_NAME`: the build runs that job once
//! against a scratch cache and writes the file, and the bundle runs the job
//! only when the file is missing. Where the build may (`exec::ahead`), the job
//! runs beside the compile, which goes on as if the file were written and
//! waits for it when the pass is done.
//!
//! The job's shell has read no startup file. What the job calls that such a
//! shell lacks, a function zsh ships or a builtin of `zsh/files`, it is
//! given, and the bundle takes the file for the job only in a shell that
//! holds the same; a job that prints is left as written, since the sources
//! would print at every start.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::exec::probe;
use crate::exec::process::output;
use crate::syntax::walk;
use crate::syntax::{Command as Statement, List};

use super::{Compiler, Cx};
use crate::diag::{Action, Declined, Error, IoContext, Result};
use crate::eval::expand::{Env, Var};
use crate::exec::cache::{Cache, Key, Outcome, Unkept};
use crate::exec::env::Vars;
use crate::exec::observe;
use crate::syntax::quote;
use crate::syntax::script::{self, Script};

const TARGET: &str = "\"$ZSH_CACHE_DIR/completions/_";

// builtins a job may call that zsh has only once `zsh/files` gives them
const FILES: [&str; 9] = [
    "zf_chgrp", "zf_chmod", "zf_chown", "zf_ln", "zf_mkdir", "zf_mv", "zf_rm", "zf_rmdir",
    "zf_sync",
];

/// What a job calls that a zsh which has read no startup file does not have.
/// The job is run with it, and its file stands in for the job only in a
/// shell that holds the same.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Helper {
    Function { name: String, file: String },
    Builtin(String),
}

impl Helper {
    fn given(&self) -> String {
        match self {
            Self::Function { name, .. } => format!("autoload -Uz -- {name}\n"),
            Self::Builtin(name) => format!("zmodload -F zsh/files b:{name}\n"),
        }
    }

    fn names(&self, called: &str) -> bool {
        match self {
            Self::Function { name, .. } | Self::Builtin(name) => name == called,
        }
    }

    fn held(&self) -> String {
        match self {
            Self::Function { name, file } => {
                format!(
                    " && ${{functions_source[{name}]-}} == {}",
                    quote::word(file)
                )
            }
            Self::Builtin(name) => format!(" && ${{builtins[{name}]-}} == defined"),
        }
    }
}

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Generated {
    pub path: PathBuf,
    pub text: String,
    running: Option<Key>,
}

enum Job {
    Ended(Outcome),
    Running(Key),
}

#[derive(Clone)]
struct Sandboxed {
    zsh: PathBuf,
    code: String,
    name: String,
    env: Vars,
}

impl Sandboxed {
    fn run(&self) -> Result<Outcome> {
        run(&self.zsh, &self.code, &self.name, &self.env)
    }
}

impl Compiler {
    pub(super) fn regenerated(
        &mut self,
        script: &Script,
        list: &List,
        lines: &RangeInclusive<usize>,
        cx: &Cx,
    ) -> Option<String> {
        if cx.analysis || cx.scope.dead || cx.scope.loops > 0 {
            return None;
        }
        let text = script.lines(lines);
        let name = target(text)?;
        let job = without_trailing_comments(text);
        let job = job.strip_suffix("&|").or_else(|| job.strip_suffix("&!"))?;
        if job.contains("&|") || job.contains("&!") {
            return None;
        }
        let Var::Scalar(cache) = self.progress.state.var("ZSH_CACHE_DIR") else {
            return None;
        };
        let program = self.progress.state.command(&name)??;
        let origin = cx.origin?;
        if self.reads_set_style(std::slice::from_ref(list)) {
            self.left_to_runtime(Some(origin), Declined::CompletionStyled(name));
            return None;
        }
        let zsh = self
            .inputs
            .zsh()
            .filter(|_| self.progress.state.exports_known())?
            .to_path_buf();
        let helpers = self.helpers(list, &zsh)?;
        let code = sandbox(origin, &self.progress.state.var("ZSH"), &helpers, job)?;
        let env = self.folder.inherited.command(&self.progress.state);
        let identity = [
            "completion-file".to_string(),
            name.clone(),
            format!("{:016x}", script::hash(&code)),
        ];
        let file = PathBuf::from(cache)
            .join("completions")
            .join(format!("_{name}"));
        let job = match self.sticky.regenerated.get(&file) {
            Some(text) => Job::Ended(Ok(text.clone())),
            None => {
                let key = Key::new(&identity, &program, &env)
                    .ok_or_else(|| Unkept::new(&identity, &program, &env, true));
                let name = name.clone();
                let job = Sandboxed {
                    zsh,
                    code,
                    name,
                    env,
                };
                started(&mut self.folder.cache, key, &job)
            }
        };
        let (generated, running) = match job {
            Job::Ended(Ok(generated)) => (generated, None),
            Job::Running(key) => (String::new(), Some(key)),
            Job::Ended(Err(failure)) => {
                self.left_to_runtime(Some(origin), Declined::CompletionJob { name, failure });
                return None;
            }
        };
        self.progress.generated.push(Generated {
            path: file,
            text: generated,
            running,
        });
        self.progress.folded += 1;
        let held: String = helpers.iter().map(Helper::held).collect();
        Some(format!("[[ -f {TARGET}{name}\"{held} ]] || {{\n{text}}}\n"))
    }

    // None when the job calls a function of the config, which the job's shell cannot be given
    fn helpers(&mut self, list: &List, zsh: &Path) -> Option<Vec<Helper>> {
        let mut helpers: Vec<Helper> = Vec::new();
        for name in called(std::slice::from_ref(list)) {
            let state = &self.progress.state;
            let plain = !name.is_empty() && name.bytes().all(quote::is_plain);
            if !plain || helpers.iter().any(|helper| helper.names(&name)) {
                continue;
            }
            if state.functions.contains_key(&name) {
                return None;
            }
            let function = state.opaque(&name, true);
            if FILES.contains(&name.as_str()) && !function {
                helpers.push(Helper::Builtin(name));
                continue;
            }
            if matches!(state.command(&name), Some(Some(_))) && !function {
                continue;
            }
            match probe::autoloads(zsh, &name, &mut self.folder) {
                Some(file) => helpers.push(Helper::Function { name, file }),
                None if function => return None,
                None => {}
            }
        }
        Some(helpers)
    }

    // the text each job running beside the pass wrote, once it has ended
    fn wait_for_jobs(&mut self) {
        self.folder.cache.join();
        for generated in &mut self.progress.generated {
            let key = generated.running.take();
            if let Some(text) = key.and_then(|key| self.folder.cache.wrote(&key)) {
                generated.text.clone_from(text);
            }
        }
    }

    pub(super) fn overlay_regenerated(&mut self) -> bool {
        self.wait_for_jobs();
        let mut changed = false;
        for generated in &self.progress.generated {
            let read = || observe::read_to_string(&generated.path).ok();
            if self.sticky.regenerated.contains_key(&generated.path)
                || read().as_deref() == Some(generated.text.as_str())
            {
                continue;
            }
            self.sticky
                .regenerated
                .insert(generated.path.clone(), generated.text.clone());
            changed = true;
        }
        changed
    }
}

// the name each command of the job runs, in the bodies of the functions it defines as well
fn called(lists: &[List]) -> Vec<String> {
    let mut names = Vec::new();
    for (_, command) in walk::commands(lists) {
        match command {
            Statement::Simple(simple) => {
                names.extend(walk::invoked(&walk::words(simple)).first().cloned());
            }
            Statement::Function(node) => names.extend(called(&node.body.lists)),
            _ => {}
        }
    }
    names
}

fn started(cache: &mut Cache, key: Result<Key, Unkept>, job: &Sandboxed) -> Job {
    let ended = match key {
        Ok(key) => {
            let beside = job.clone();
            if cache.start(&key, move || beside.run().ok()) {
                return Job::Running(key);
            }
            cache.get_or_run(Some(key), || job.run())
        }
        Err(unkept) => cache.run_unkept(unkept, || job.run()),
    };
    Job::Ended(ended.unwrap_or_else(|error| Err(error.to_string())))
}

fn target(text: &str) -> Option<String> {
    let mut names = text.match_indices(TARGET).map(|(at, _)| {
        let rest = &text[at + TARGET.len()..];
        rest.split_once('"').map(|(name, _)| name)
    });
    let first = names.next()??;
    let plain = !first.is_empty() && first.bytes().all(quote::is_plain);
    (plain && names.all(|name| name == Some(first))).then(|| first.to_string())
}

fn without_trailing_comments(text: &str) -> &str {
    let mut end = text.trim_end();
    while let Some((head, last)) = end.rsplit_once('\n') {
        if !last.trim_start().starts_with('#') {
            break;
        }
        end = head.trim_end();
    }
    end
}

fn sandbox(origin: &Path, zsh: &Var, helpers: &[Helper], job: &str) -> Option<String> {
    let origin = quote::word(origin.to_str()?);
    let zsh = match zsh {
        Var::Scalar(zsh) => format!("ZSH={}\n", quote::word(zsh)),
        _ => String::new(),
    };
    let given: String = helpers.iter().map(Helper::given).collect();
    Some(format!("0={origin}\n{zsh}{given}{job}\n"))
}

fn run(zsh: &Path, code: &str, name: &str, env: &Vars) -> Result<Outcome> {
    let scratch = observe::scratch("dot-zsh-completion.").map_err(Error::Scratch)?;
    let completions = scratch.path().join("completions");
    std::fs::create_dir_all(&completions).context(Action::Create, &completions)?;
    let mut command = Command::new(zsh);
    command
        .args(["-fc", code])
        .current_dir(scratch.path())
        .env_clear()
        .envs(env)
        .env("ZSH_CACHE_DIR", scratch.path())
        .stdin(Stdio::null());
    let captured = output(&mut command, TIMEOUT).map_err(Error::Job)?;
    let file = completions.join(format!("_{name}"));
    let printed = [&captured.stderr, &captured.stdout]
        .into_iter()
        .find(|printed| !printed.is_empty());
    Ok(match observe::read_to_string(&file) {
        _ if printed.is_some() => Err(format!("job printed: {}", first_line(printed))),
        Ok(text) if !text.trim().is_empty() => Ok(text),
        _ if !captured.status.success() => Err(format!("job failed: {}", captured.status)),
        _ => Err("job wrote no file".to_string()),
    })
}

// what the sources would print at every start, the bundle never
fn first_line(printed: Option<&Vec<u8>>) -> String {
    let text = String::from_utf8_lossy(printed.map_or(&[], Vec::as_slice));
    text.lines().next().unwrap_or_default().to_string()
}

#[cfg(test)]
#[path = "../../tests/unit/compile/regenerate_tests.rs"]
mod tests;
