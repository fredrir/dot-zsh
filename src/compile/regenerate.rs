//! oh-my-zsh plugins that rewrite a completion file in the background on each
//! start, `$ZSH_CACHE_DIR/completions/_NAME`: the build runs that job once
//! against a scratch cache and writes the file, and the bundle runs the job
//! only when the file is missing.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::exec::process::output;
use crate::syntax::List;

use super::{Compiler, Cx};
use crate::diag::{Action, Declined, Error, IoContext, Result};
use crate::eval::expand::{Env, Var};
use crate::exec::cache::{Key, Outcome};
use crate::exec::env::Vars;
use crate::exec::observe;
use crate::syntax::quote;
use crate::syntax::script::{self, Script};

const TARGET: &str = "\"$ZSH_CACHE_DIR/completions/_";

const PRELUDE: &str = "zmodload -F zsh/files b:zf_mv\nautoload -Uz is-at-least\n";

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Generated {
    pub path: PathBuf,
    pub text: String,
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
            .filter(|_| self.progress.state.exports_known())?;
        let code = sandbox(origin, &self.progress.state.var("ZSH"), job)?;
        let env = self.folder.inherited.command(&self.progress.state);
        let identity = [
            "completion-file".to_string(),
            name.clone(),
            format!("{:016x}", script::hash(&code)),
        ];
        let file = PathBuf::from(cache)
            .join("completions")
            .join(format!("_{name}"));
        let outcome = match self.sticky.regenerated.get(&file) {
            Some(text) => Ok(text.clone()),
            None => {
                let key = Key::new(&identity, &program, &env);
                self.folder
                    .cache
                    .get_or_run(key, || run(zsh, &code, &name, &env))
                    .unwrap_or_else(|error| Err(error.to_string()))
            }
        };
        match outcome {
            Ok(generated) => {
                self.progress.generated.push(Generated {
                    path: file,
                    text: generated,
                });
                self.progress.folded += 1;
                Some(format!("[[ -f {TARGET}{name}\" ]] || {{\n{text}}}\n"))
            }
            Err(failure) => {
                self.left_to_runtime(Some(origin), Declined::CompletionJob { name, failure });
                None
            }
        }
    }

    pub(super) fn overlay_regenerated(&mut self) -> bool {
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

fn sandbox(origin: &Path, zsh: &Var, job: &str) -> Option<String> {
    let origin = quote::word(origin.to_str()?);
    let zsh = match zsh {
        Var::Scalar(zsh) => format!("ZSH={}\n", quote::word(zsh)),
        _ => String::new(),
    };
    Some(format!("0={origin}\n{zsh}{PRELUDE}{job}\n"))
}

fn run(zsh: &Path, code: &str, name: &str, env: &Vars) -> Result<Outcome> {
    let scratch = tempfile::Builder::new()
        .prefix("dot-zsh-completion.")
        .tempdir()
        .map_err(Error::Scratch)?;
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
    Ok(match observe::read_to_string(&file) {
        Ok(text) if !text.trim().is_empty() => Ok(text),
        _ if !captured.status.success() => Err(format!("job failed: {}", captured.status)),
        _ => Err("job wrote no file".to_string()),
    })
}

#[cfg(test)]
#[path = "../../tests/unit/compile/regenerate_tests.rs"]
mod tests;
