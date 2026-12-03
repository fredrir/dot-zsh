use std::path::Path;

use crate::compile::constants::Constants;
use crate::diag::{Error, Result};
use crate::syntax::quote;

const WHENCE: &str = include_str!("../../assets/whence.zsh");

pub(crate) fn bundle(
    path: &Path,
    source: &Path,
    origins: &Path,
    constants: &Constants,
    helpers: &[&str],
    body: &str,
) -> Result<String> {
    let bundle = plain(path)?;
    let wordcode = format!("{bundle}.zwc");
    let staging = format!("{bundle}.$$.zwc");
    let origins = plain(origins)?;
    let wrappers = WHENCE
        .replace("@BUNDLE@", bundle)
        .replace("@ORIGINS@", origins);
    let declarations = constants.declarations() + &helpers.concat() + &wrappers;
    let newline = if body.is_empty() || body.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let body = format!("{{\n{body}{newline}}}\n");
    let id = crate::syntax::script::hash(&format!("{declarations}{body}"));
    let header = format!("# dot-zsh: {id:016x} generated from {}", source.display());
    let expected = quote::word(&header);
    let prelude = format!(
        "{header}\n\
         [[ ${{ZSH_EVAL_CONTEXT##*:}} == filecode ]] || {{ {{ zcompile -U {staging} {bundle} && {{ command sync {staging} 2>/dev/null; IFS= read -r __dz_head < {bundle} }} && [[ $__dz_head == {expected} ]] && command mv -f {staging} {wordcode} || command rm -f {staging} }} &! }}\n\
         {declarations}",
    );
    crate::syntax::script::parse(&prelude).map_err(Error::Prelude)?;
    Ok(prelude + &body)
}

fn plain(path: &Path) -> Result<&str> {
    path.to_str()
        .filter(|text| quote::is_plain_path(text))
        .ok_or_else(|| Error::OutputPath(path.to_path_buf()))
}
