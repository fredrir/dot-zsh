use std::path::PathBuf;

use super::compile::Compiled;
use super::plan::{Plan, Target};
use crate::diag::{Action, Declined, Diagnostic, Error, IoContext, Result};
use crate::emit::wordcode;
use crate::exec::observe;
use crate::exec::shell;
use crate::integrations::autosuggest;

pub(super) fn autosuggest(plan: &Plan, target: &Target, compiled: &mut Compiled) -> Result<()> {
    if !compiled.output.body.contains(autosuggest::PLACEHOLDER) {
        return Ok(());
    }
    let preliminary = compiled.bundle(target)?;
    let code = match binding(plan, target, compiled, &preliminary) {
        Ok(code) => code,
        Err(reason) => {
            compiled
                .output
                .diagnostics
                .skip(Diagnostic::AutosuggestUnbound(reason));
            String::new()
        }
    };
    compiled.output.body = compiled
        .output
        .body
        .replacen(autosuggest::PLACEHOLDER, &code, 1);
    Ok(())
}

fn binding(
    plan: &Plan,
    target: &Target,
    compiled: &mut Compiled,
    preliminary: &str,
) -> Result<String, Declined> {
    let (Ok(zsh), Ok(startup_dir)) = (&plan.zsh, plan.zdotdir()) else {
        return Ok(String::new());
    };
    let mut scratch = None;
    let prepare = || -> Result<PathBuf> {
        let made = observe::scratch("dot-zsh-bundle.").map_err(Error::Scratch)?;
        let name = target.bundle.file_name().unwrap_or_default();
        let bundle = scratch.insert(made).path().join(name);
        std::fs::write(&bundle, preliminary).context(Action::Write, &bundle)?;
        wordcode::compile(&zsh.path, &bundle, &plan.inherited.zsh())?;
        Ok(bundle)
    };
    let launch = shell::Launch {
        zsh: &zsh.path,
        startup_dir,
        system_dir: &plan.system_dir,
        env: plan.inherited.command(&plan.state()),
        compdump: None,
        kept: None,
    };
    let output = &mut compiled.output;
    let code = autosuggest::binding(&mut output.cache, &launch, preliminary, prepare)?.code()?;
    match output.mentions_alias_set_before(&code) {
        true => Err(Declined::AliasSetBefore),
        false => Ok(code),
    }
}
