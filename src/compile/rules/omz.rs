use std::path::PathBuf;

use super::{Helper, function_call, unfollowed};
use crate::compile::{Compiler, Cx, Mode};
use crate::eval::expand::{self, Env, Var};
use crate::syntax::Word;

pub(in crate::compile) fn omz_source(
    compiler: &mut Compiler,
    args: &[Word],
    rewrite: bool,
    cx: &Cx,
) -> (Option<String>, bool) {
    if !compiler.helper_ok(Helper::OmzSource) || compiler.progress.state.omz_alias_styles {
        return unfollowed(compiler);
    }
    let [arg] = args else {
        return unfollowed(compiler);
    };
    let Some(relative) = expand::arg(arg, &compiler.progress.state) else {
        return unfollowed(compiler);
    };
    let (Var::Scalar(zsh), custom) = (
        compiler.progress.state.var("ZSH"),
        compiler.progress.state.var("ZSH_CUSTOM"),
    ) else {
        return unfollowed(compiler);
    };
    let custom = match custom {
        Var::Scalar(custom) => custom,
        Var::Unset => String::new(),
        _ => return unfollowed(compiler),
    };
    let path = [format!("{custom}/{relative}"), format!("{zsh}/{relative}")]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| crate::exec::observe::is_file(path));
    let Some(path) = path else {
        return (rewrite.then(|| ":\n".to_string()), false);
    };
    let deferral = compiler.inputs.deferral();
    let wanted = deferral.plugin(&relative) || deferral.file(&path);
    let text = compiler.deferred(wanted, &path, cx, |compiler, cx| {
        compiler
            .inline_file(&path, Mode::Function, rewrite, cx)
            .map(|text| function_call(&text, std::slice::from_ref(&relative)))
    });
    (text, false)
}
