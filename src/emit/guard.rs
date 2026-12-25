use std::path::{Path, PathBuf};

use crate::diag::{Error, Result};
use crate::exec::observe;
use crate::syntax::quote;

pub(crate) fn guard(
    path: &Path,
    bundle: &Path,
    sources: &[PathBuf],
    profile: Option<&Path>,
) -> Result<String> {
    let word = |path: &Path| {
        path.to_str()
            .map(quote::word)
            .ok_or_else(|| Error::NotUtf8(path.to_path_buf()))
    };
    let guard = word(path)?;
    let link = "${ZDOTDIR:-$HOME}/.zprofile";
    let profile = match profile {
        Some(profile) => format!("{link} -ef {}", word(profile)?),
        None => format!("! -e {link}"),
    };
    let stale = sources
        .iter()
        .map(|source| Ok(format!("{} -nt {guard}", word(source)?)))
        .collect::<Result<Vec<_>>>()?
        .join(" ||\n  ");
    let text = format!(
        "# dot-zsh: global startup files compiled into {bundle}\n\
         [[ -r {bundle_word} && {profile} ]] || return 0\n\
         [[ {stale} ]] && return 0\n\
         setopt no_global_rcs\n\
         typeset -g {flag}=1\n",
        bundle = bundle.display(),
        bundle_word = word(bundle)?,
        flag = crate::compile::system::FLAG,
    );
    crate::syntax::script::parse(&text).map_err(Error::Guard)?;
    Ok(text)
}

pub(crate) fn guard_stale(path: &Path, text: &str, sources: &[PathBuf]) -> bool {
    let modified = |path: &Path| {
        observe::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    };
    let current = observe::read_to_string(path).ok();
    match (current.as_deref(), modified(path)) {
        (Some(current), Some(written)) if current == text => sources
            .iter()
            .filter_map(|source| modified(source))
            .any(|source| source > written),
        _ => true,
    }
}
