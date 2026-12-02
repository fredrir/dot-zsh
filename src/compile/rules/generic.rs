use std::path::PathBuf;

use crate::syntax::{Redirect, RedirectKind, Simple};

use crate::compile::ledger::{ANY, Namespace};
use crate::compile::{Compiler, Cx, Mode};
use crate::diag::Diagnostic;
use crate::eval::expand;
use crate::eval::state::State;
use crate::integrations::{path_helper, substitutes};
use crate::syntax::known::Known;
use crate::syntax::quote;
use crate::syntax::script::{self, Script};
use crate::syntax::walk;

pub(in crate::compile) fn discards_stderr(redirect: &Redirect) -> bool {
    redirect.fd == 2
        && matches!(redirect.kind, RedirectKind::Write | RedirectKind::Clobber)
        && redirect.target.text() == "/dev/null"
}

pub(in crate::compile) fn source(
    compiler: &mut Compiler,
    args: &[String],
    rewrite: bool,
    cx: &Cx,
) -> (Option<String>, bool) {
    let [arg] = args else {
        return (None, false);
    };
    if let Some(inner) = arg
        .strip_prefix("<(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return (generated(compiler, inner, rewrite, cx), false);
    }
    let Some(path) =
        expand::scalar(arg, &compiler.progress.state).filter(|path| path.starts_with('/'))
    else {
        return (None, false);
    };
    let path = PathBuf::from(path);
    if !path.is_file() {
        return (None, false);
    }
    let wanted = compiler.inputs.deferral().file(&path);
    let text = compiler.deferred(wanted, &path, cx, |compiler, cx| {
        compiler.inline_file(&path, Mode::Plain, rewrite, cx)
    });
    (text, false)
}

fn generated(compiler: &mut Compiler, inner: &str, rewrite: bool, cx: &Cx) -> Option<String> {
    let argv = substituted(compiler, inner)?;
    let script = output(compiler, &argv)?;
    compiler.inline_generated(&script, Mode::Plain, rewrite, cx, false)
}

pub(in crate::compile) fn eval(
    compiler: &mut Compiler,
    simple: &Simple,
    args: &[String],
    rewrite: bool,
    cx: &Cx,
) -> (Option<String>, bool) {
    let [arg] = args else {
        return (None, false);
    };
    let Some((inner, quoted)) = substitution(arg) else {
        return (None, false);
    };
    let Some(argv) = substituted(compiler, inner) else {
        return (None, false);
    };
    if path_helper::emulates(&argv) {
        return (emulated(compiler, simple, rewrite), false);
    }
    if !quoted {
        return (None, false);
    }
    let text = output(compiler, &argv)
        .filter(|script| walk::file_returns(&script.program.lists) == Some(0))
        .and_then(|script| compiler.inline_generated(&script, Mode::Plain, rewrite, cx, true));
    (text, false)
}

fn substituted(compiler: &Compiler, inner: &str) -> Option<Vec<String>> {
    let program = script::parse(inner).ok()?;
    let [list] = program.lists.as_slice() else {
        return None;
    };
    let simple = walk::sole_simple(list)?;
    if !simple.assigns.is_empty() || !simple.redirects.iter().all(discards_stderr) {
        return None;
    }
    compiler.static_args(&walk::words(simple))
}

fn output(compiler: &mut Compiler, argv: &[String]) -> Option<Script> {
    if !compiler.folder.applies(argv, &compiler.progress.state) {
        return None;
    }
    let output = match compiler.folder.run(argv, &compiler.progress.state) {
        Ok(output) => output,
        Err(failure) => {
            compiler
                .progress
                .diagnostics
                .warn(Diagnostic::FoldFailed(failure));
            return None;
        }
    };
    compiler.parse_generated(&output).ok()
}

fn substitution(arg: &str) -> Option<(&str, bool)> {
    let (arg, quoted) = match arg
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        Some(inner) => (inner, true),
        None => (arg, false),
    };
    if let Some(inner) = arg
        .strip_prefix("$(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return Some((inner, quoted));
    }
    arg.strip_prefix('`')
        .and_then(|rest| rest.strip_suffix('`'))
        .filter(|inner| !inner.contains(['\\', '`', '"']))
        .map(|inner| (inner, quoted))
}

fn emulated(compiler: &mut Compiler, simple: &Simple, rewrite: bool) -> Option<String> {
    compiler.progress.state.forget("PATH");
    compiler.progress.state.forget("MANPATH");
    let original = script::reprint(simple)?;
    let helper = match path_helper::PathHelper::load(compiler.inputs.path_helper_root()) {
        Ok(helper) => helper,
        Err(reason) => {
            compiler
                .progress
                .diagnostics
                .skip(Diagnostic::PathHelperLeft(reason));
            return None;
        }
    };
    let text = helper.code(&original);
    script::parse(&text).ok()?;
    compiler.sticky.dependencies.extend(helper.sources);
    rewrite.then_some(text)
}

#[derive(Clone, Copy)]
pub(in crate::compile) struct Place {
    pub current: bool,
    pub top_level: bool,
}

pub(in crate::compile) fn substitute(
    compiler: &mut Compiler,
    inner: &str,
    original: &str,
    place: Place,
) -> Option<(String, Option<&'static str>)> {
    let argv = substituted(compiler, inner)?;
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["emulate"] => {
            (place.top_level && compiler.emulation_is_zsh()).then(|| ("zsh".to_string(), None))
        }
        ["command", "-v", name] if place.current => {
            compiler.command_path(name).map(|path| (path, None))
        }
        _ => native_substitute(compiler, &argv, original)
            .map(|(expansion, helper)| (expansion, Some(helper))),
    }
}

fn native_substitute(
    compiler: &mut Compiler,
    argv: &[String],
    original: &str,
) -> Option<(String, &'static str)> {
    let substitute = substitutes::substitute(argv)?;
    let build_path;
    let state = match compiler.progress.state.command(&argv[0]) {
        Some(Some(_)) => &compiler.progress.state,
        Some(None) => return None,
        None => {
            build_path = State::new(
                std::collections::BTreeMap::new(),
                String::new(),
                compiler.inputs.build_path().to_vec(),
            );
            &build_path
        }
    };
    let matches = compiler
        .folder
        .run(argv, state)
        .is_ok_and(|output| (substitute.matches)(&output));
    if !matches {
        compiler
            .progress
            .diagnostics
            .skip(Diagnostic::UnexpectedOutput(argv.to_vec()));
        return None;
    }
    Some(((substitute.expansion)(original), substitute.helper))
}

const SHELL_WORDS: &str = "\
    ! - . : [ [[ { } alias autoload bg bindkey break builtin bye cap case cd chdir chgrp chmod \
    chown clone command compadd comparguments compcall compctl compdescribe compfiles compgroups \
    compquote compset comptags comptry compvalues continue coproc declare dirs disable disown do \
    done echo echotc echoti elif else emulate enable end esac eval example exec exit export \
    false fc fg fi float for foreach function functions getcap getln getopts hash history if \
    integer jobs kill let limit ln local log logout mkdir mv nameref nocorrect noglob \
    pcre_compile pcre_match pcre_study popd print printf private pushd pushln pwd r read \
    readonly rehash repeat return rm rmdir sched select set setcap setopt shift source stat \
    strftime suspend sync syserror sysopen sysread sysseek syswrite test then time times trap \
    true ttyctl type typeset ulimit umask unalias unfunction unhash unlimit unset unsetopt until \
    vared wait whence where which while zcompile zcurses zdelattr zf_chgrp zf_chmod zf_chown \
    zf_ln zf_mkdir zf_mv zf_rm zf_rmdir zf_sync zformat zftp zgdbmpath zgetattr zle zlistattr \
    zmodload zparseopts zprof zpty zregexparse zselect zsetattr zsocket zstat zstyle zsystem \
    ztcp ztie zuntie";

impl Compiler {
    fn command_path(&self, name: &str) -> Option<String> {
        if name.contains('/')
            || !name.bytes().all(quote::is_plain)
            || SHELL_WORDS.split_whitespace().any(|word| word == name)
            || self.shadowed(name)
        {
            return None;
        }
        let path = self.progress.state.command(name)??;
        path.to_str()
            .filter(|path| quote::is_plain_path(path) && !path.contains("//"))
            .map(str::to_string)
    }

    fn shadowed(&self, name: &str) -> bool {
        let names = self.progress.ledger.units.iter().map(|unit| &unit.names);
        let defined = names
            .chain(self.progress.ledger.collecting())
            .flat_map(|names| names.defined.iter())
            .chain(self.progress.ledger.events.iter().map(|(_, key)| key));
        self.progress.state.functions.contains_key(name)
            || self.progress.state.aliases.contains(name)
            || defined.into_iter().any(|(kind, defined)| {
                matches!(kind, Namespace::Function | Namespace::Alias)
                    && (defined == name || defined == ANY)
            })
    }

    fn emulation_is_zsh(&self) -> bool {
        !self.sticky.emulation_changed && !self.shadowed("emulate")
    }
}

pub(in crate::compile) fn remove(words: &[String], rewrite: bool) -> Option<String> {
    let [command, rm, flags, rest @ ..] = words else {
        return None;
    };
    let files = match rest {
        [dashes, files @ ..] if dashes == "--" => files,
        files => files,
    };
    let forced = matches!(flags.as_str(), "-f" | "-rf" | "-fr" | "-Rf" | "-fR");
    if Known::parse(command) != Some(Known::Command) || rm != "rm" || !forced || files.is_empty() {
        return None;
    }
    if !files.iter().all(|file| is_test_word(file)) {
        return None;
    }
    let absent: Vec<String> = files
        .iter()
        .map(|file| format!("! -e {file} && ! -L {file}"))
        .collect();
    let text = format!("[[ {} ]] || {}\n", absent.join(" && "), words.join(" "));
    rewrite.then_some(text)
}

fn is_test_word(word: &str) -> bool {
    let plain = |byte: u8| quote::is_plain(byte) && byte != b'=';
    if !word.is_empty() && word.bytes().all(plain) {
        return true;
    }
    word.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .is_some_and(|inner| {
            !inner.is_empty()
                && inner
                    .bytes()
                    .all(|byte| plain(byte) || matches!(byte, b'$' | b'{' | b'}'))
        })
}

#[cfg(test)]
#[path = "../../../tests/unit/compile/rules/generic_tests.rs"]
mod tests;
