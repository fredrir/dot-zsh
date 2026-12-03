use std::path::{Path, PathBuf};
use std::time::Duration;

use super::cache::{self, Cache, Key};
use super::env::Inherited;
use super::fold::Folder;
use crate::diag::ZshError;
use crate::eval::state::State;
use crate::syntax::script;

pub(crate) const TIMEOUT: Duration = Duration::from_secs(60);

const SAME_EXPANSION: &str = "eval \"$1\" && eval \"__dz_left() {\n$2\n}\" && setopt no_aliases && \
eval \"__dz_right() {\n$3\n}\" && [[ $functions[__dz_left] == \"$functions[__dz_right]\" ]] || exit\n\
unalias -m '*' 2>/dev/null; unalias -s -m '*' 2>/dev/null; setopt aliases\n\
eval \"$4\" && eval \"__dz_text() {\n$5\n}\" && setopt no_aliases && \
eval \"__dz_code() {\n$5\n}\" && [[ $functions[__dz_text] == \"$functions[__dz_code]\" ]] && print same";

pub(crate) struct Expansion<'a> {
    pub aliases: &'a str,
    pub original: &'a str,
    pub expanded: &'a str,
    pub seen: &'a str,
    pub protected: &'a str,
}

pub(crate) fn same_expansion(zsh: &Path, expansion: &Expansion, folder: &mut Folder) -> bool {
    let program = zsh.to_string_lossy().into_owned();
    let parts = [
        expansion.aliases,
        expansion.original,
        expansion.expanded,
        expansion.seen,
        expansion.protected,
    ];
    let identity: Vec<String> = [program.clone(), "alias-expansion".to_string()]
        .into_iter()
        .chain(
            parts
                .iter()
                .map(|part| format!("{:016x}", script::hash(part))),
        )
        .collect();
    let argv: Vec<String> = [
        program,
        "-fc".to_string(),
        SAME_EXPANSION.to_string(),
        "zsh".to_string(),
    ]
    .into_iter()
    .chain(parts.iter().map(ToString::to_string))
    .collect();
    let env = folder.inherited.zsh();
    matches!(
        folder.cache.get_or_run(Key::new(&identity, zsh, &env), || {
            cache::run(&argv, zsh, &env, TIMEOUT)
        }),
        Ok(Ok(output)) if output.trim() == "same"
    )
}

pub(crate) fn loads_module(zsh: &Path, module: &str, folder: &mut Folder) -> bool {
    let program = zsh.to_string_lossy().into_owned();
    let identity = [program.clone(), "module".to_string(), module.to_string()];
    let argv = [
        program,
        "-fc".to_string(),
        "zmodload -- \"$1\" && print loaded".to_string(),
        "zsh".to_string(),
        module.to_string(),
    ];
    let env = folder.inherited.zsh();
    matches!(
        folder.cache.get_or_run(Key::new(&identity, zsh, &env), || {
            cache::run(&argv, zsh, &env, TIMEOUT)
        }),
        Ok(Ok(output)) if output.trim() == "loaded"
    )
}

pub(crate) fn shell(login: Option<&Path>, search: &State) -> Option<PathBuf> {
    login
        .filter(|shell| {
            shell
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("zsh"))
        })
        .and_then(|shell| search.command(&shell.to_string_lossy()).flatten())
        .or_else(|| search.command("zsh").flatten())
}

pub(crate) fn shell_version(
    zsh: &Path,
    cache: &mut Cache,
    inherited: &Inherited,
) -> Result<String, ZshError> {
    let argv = [
        zsh.to_string_lossy().into_owned(),
        "-fc".to_string(),
        "print -r -- $ZSH_VERSION".to_string(),
    ];
    let env = inherited.zsh();
    let output = cache
        .get_or_run(Key::new(&argv, zsh, &env), || {
            cache::run(&argv, zsh, &env, TIMEOUT)
        })
        .map_err(|error| error.to_string())
        .and_then(|outcome| outcome)
        .map_err(ZshError::VersionFailed)?;
    match output.trim() {
        "" => Err(ZshError::VersionUnknown(zsh.to_path_buf())),
        version => Ok(version.to_string()),
    }
}
