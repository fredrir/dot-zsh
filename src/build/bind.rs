use super::compile::Compiled;
use super::plan::{Plan, Target};
use crate::diag::{Action, Declined, Diagnostic, Error, IoContext, Result};
use crate::emit::wordcode;
use crate::exec::shell;
use crate::integrations::autosuggest;

pub(super) fn autosuggest(
    plan: &Plan,
    target: &Target,
    compiled: &mut Compiled,
    dry_run: bool,
) -> Result<()> {
    if !compiled.output.body.contains(autosuggest::PLACEHOLDER) {
        return Ok(());
    }
    let preliminary = compiled.bundle(target)?;
    let code = match binding(plan, target, compiled, &preliminary, dry_run) {
        Ok(code) => code,
        Err(Declined::NotRecorded) => String::new(),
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
    dry_run: bool,
) -> Result<String, Declined> {
    let (Ok(zsh), Ok(startup_dir)) = (&plan.zsh, plan.zdotdir()) else {
        return Ok(String::new());
    };
    let scratch = tempfile::Builder::new()
        .prefix("dot-zsh-bundle.")
        .tempdir()
        .map_err(|error| Declined::Recording(Error::Scratch(error).to_string()))?;
    let bundle = scratch
        .path()
        .join(target.bundle.file_name().unwrap_or_default());
    let prepare = || {
        std::fs::write(&bundle, preliminary).context(Action::Write, &bundle)?;
        wordcode::compile(&zsh.path, &bundle, &plan.inherited.zsh())
    };
    let launch = shell::Launch {
        zsh: &zsh.path,
        startup_dir,
        system_dir: &plan.system_dir,
        env: plan.inherited.command(&plan.state()),
    };
    let output = &mut compiled.output;
    let code = autosuggest::binding(
        &mut output.cache,
        &launch,
        &bundle,
        preliminary,
        !dry_run,
        prepare,
    )?
    .code()?;
    match output.mentions_alias_set_before(&code) {
        true => Err(Declined::AliasSetBefore),
        false => Ok(code),
    }
}
