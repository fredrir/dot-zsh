use std::path::PathBuf;

use super::{Helper, function_call};
use crate::compile::{Compiler, Cx, Mode};
use crate::eval::expand::{self, Env, Var};

pub(in crate::compile) fn omz_source(
    compiler: &mut Compiler,
    args: &[String],
    rewrite: bool,
    cx: &Cx,
) -> (Option<String>, bool) {
    if !compiler.helper_ok(Helper::OmzSource) || compiler.progress.state.omz_alias_styles {
        return (None, false);
    }
    let [arg] = args else {
        return (None, false);
    };
    let Some(relative) = expand::scalar(arg, &compiler.progress.state) else {
        return (None, false);
    };
    let (Var::Scalar(zsh), custom) = (
        compiler.progress.state.var("ZSH"),
        compiler.progress.state.var("ZSH_CUSTOM"),
    ) else {
        return (None, false);
    };
    let custom = match custom {
        Var::Scalar(custom) => custom,
        Var::Unset => String::new(),
        _ => return (None, false),
    };
    let path = [format!("{custom}/{relative}"), format!("{zsh}/{relative}")]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file());
    let Some(path) = path else {
        return (rewrite.then(|| ":\n".to_string()), false);
    };
    let wanted = compiler.inputs.deferral().plugin(&relative);
    let text = compiler.deferred(wanted, &path, cx, |compiler, cx| {
        compiler
            .inline_file(&path, Mode::Function, rewrite, cx)
            .map(|text| function_call(&text, std::slice::from_ref(&relative)))
    });
    (text, false)
}
