use super::compile::Compiled;
use super::plan::{Plan, Target};
use crate::diag::{Declined, Diagnostic, Result};
use crate::emit::wordcode;
use crate::exec;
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
    let code = binding(plan, target, compiled, &preliminary, dry_run);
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
) -> String {
    let Ok(zsh) = &plan.zsh else {
        return String::new();
    };
    let prepare = || {
        exec::write_atomic(&target.bundle, preliminary)?;
        wordcode::compile(&zsh.path, &target.bundle)
    };
    let output = &mut compiled.output;
    let code = autosuggest::binding(
        &mut output.cache,
        &zsh.path,
        &target.bundle,
        preliminary,
        &plan.shell_ambient(),
        !dry_run,
        prepare,
    )
    .and_then(|binding| binding.code())
    .and_then(|code| match output.mentions_alias_set_before(&code) {
        true => Err(Declined::AliasSetBefore),
        false => Ok(code),
    });
    match code {
        Ok(code) => code,
        Err(reason) => {
            if !dry_run {
                output
                    .diagnostics
                    .skip(Diagnostic::AutosuggestUnbound(reason));
            }
            String::new()
        }
    }
}
