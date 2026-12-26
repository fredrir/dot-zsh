use crate::syntax::{Redirect, RedirectKind, Simple, Word};

use crate::compile::ledger::{Namespace, may_be};
use crate::compile::{Compiler, Cx, Mode};
use crate::diag::{Declined, Diagnostic, Unknowable};
use crate::eval::expand::{self, Opaque};
use crate::eval::options::Held;
use crate::eval::state::State;
use crate::integrations::{path_helper, substitutes};
use crate::syntax::known::Known;
use crate::syntax::quote;
use crate::syntax::script::{self, Script};
use crate::syntax::walk;

pub(in crate::compile) fn discards_stderr(redirect: &Redirect) -> bool {
    redirect.fd == 2
        && matches!(redirect.kind, RedirectKind::Write | RedirectKind::Clobber)
        && expand::arg(&redirect.target, &Opaque).as_deref() == Some("/dev/null")
}

pub(in crate::compile) fn source(
    compiler: &mut Compiler,
    args: &[Word],
    rewrite: bool,
    cx: &Cx,
) -> (Option<String>, bool) {
    let Some((arg, rest)) = args.split_first() else {
        return (None, false);
    };
    let rewrite = rewrite && rest.is_empty();
    if let Some(inner) = arg
        .text()
        .strip_prefix("<(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return (generated(compiler, inner, rewrite, cx), false);
    }
    // under `sh` and `ksh` a file that is not there ends the file that asks for it
    let Some(path) = compiler.source_path(arg) else {
        if compiler.posix() {
            compiler.may_stop();
        }
        compiler.source_any(arg, cx);
        return (None, false);
    };
    if !compiler.sourceable(&path) {
        if compiler.posix() {
            compiler.may_stop();
        }
        return (None, false);
    }
    let wanted = compiler.inputs.deferral().file(&path);
    let text = compiler.deferred(wanted, &path, cx, |compiler, cx| {
        compiler.inline_file(&path, Mode::Plain, rewrite, cx)
    });
    (text, compiler.ended_shell && !wanted)
}

fn generated(compiler: &mut Compiler, inner: &str, rewrite: bool, cx: &Cx) -> Option<String> {
    let script = substituted(compiler, inner).and_then(|argv| output(compiler, &argv));
    let Some(script) = script else {
        compiler.lose("source", Unknowable::Output);
        compiler.unknown_code();
        return None;
    };
    compiler.inline_generated(&script, Mode::Plain, rewrite, cx, false)
}

pub(in crate::compile) fn eval(
    compiler: &mut Compiler,
    simple: &Simple,
    args: &[Word],
    rewrite: bool,
    cx: &Cx,
) -> (Option<String>, bool) {
    let substitution = match args {
        [arg] => substitution(arg.text()),
        _ => None,
    };
    let Some((inner, quoted)) = substitution else {
        return (read_eval(compiler, args, cx), false);
    };
    let Some(argv) = substituted(compiler, inner) else {
        compiler.lose("eval", Unknowable::Output);
        compiler.unknown_code();
        compiler.eval_may_return(None, cx);
        return (None, false);
    };
    if path_helper::emulates(&argv) {
        return (emulated(compiler, simple, rewrite), false);
    }
    let Some(script) = output(compiler, &argv).filter(|_| quoted) else {
        compiler.lose("eval", Unknowable::Output);
        compiler.unknown_code();
        compiler.eval_may_return(None, cx);
        return (None, false);
    };
    let rewrite = rewrite && walk::file_returns(&script.program.lists) == Some(0);
    compiler.eval_begins();
    let text = compiler.inline_generated(&script, Mode::Plain, rewrite, cx, true);
    compiler.eval_may_return(Some(&script), cx);
    (text, false)
}

fn read_eval(compiler: &mut Compiler, args: &[Word], cx: &Cx) -> Option<String> {
    let values = compiler.static_args(args);
    let restores = |held| matches!(held, Held::RestoringCode(_));
    if values.is_none() && compiler.restored(args, restores) {
        return None;
    }
    text(compiler, "eval", values.map(|values| values.join(" ")), cx)
}

/// Follows text `command` runs where it stands, as `eval` runs its words:
/// `None` is text the build cannot compute.
pub(in crate::compile) fn text(
    compiler: &mut Compiler,
    command: &str,
    text: Option<String>,
    cx: &Cx,
) -> Option<String> {
    match text.map(Script::parse) {
        Some(Ok(script)) => {
            compiler.eval_begins();
            let text = compiler.inline_generated(&script, Mode::Plain, false, cx, true);
            compiler.eval_may_return(Some(&script), cx);
            text
        }
        Some(Err(_)) => {
            compiler.lose(command, Unknowable::Unparsed);
            compiler.unknown_code();
            compiler.eval_may_return(None, cx);
            None
        }
        None => {
            compiler.unknown_code();
            compiler.eval_may_return(None, cx);
            None
        }
    }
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
    compiler.static_args(&simple.words)
}

fn output(compiler: &mut Compiler, argv: &[String]) -> Option<Script> {
    let program = argv
        .first()
        .is_some_and(|name| !compiler.not_the_program(name));
    if !compiler.folder.applies(argv, &compiler.progress.state)
        || !compiler.progress.state.exports_known()
        || !program
    {
        return None;
    }
    let failure = match compiler.folder.run(argv, &compiler.progress.state) {
        Ok(Ok(output)) => return Script::parse(output).ok(),
        Ok(Err(failure)) => failure,
        Err(error) => error.to_string(),
    };
    compiler
        .progress
        .diagnostics
        .warn(Diagnostic::FoldFailed(failure));
    None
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
            let unreadable = matches!(reason, Declined::Unreadable { .. });
            compiler
                .progress
                .diagnostics
                .push(Diagnostic::PathHelperLeft(reason), unreadable);
            return None;
        }
    };
    let text = helper.code(&original);
    script::parse(&text).ok()?;
    compiler.progress.dependencies.extend(helper.sources);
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
    if !compiler.progress.state.exports_known() || compiler.not_the_program(&argv[0]) {
        return None;
    }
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
    state.command(&argv[0]).flatten()?;
    let matches = compiler.folder.prints(argv, state, substitute.matches);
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

    /// Whether zsh may run something other than the program on the search
    /// path for a command of this name: a function, an alias, a builtin.
    pub(in crate::compile) fn not_the_program(&self, name: &str) -> bool {
        !name.contains('/')
            && (SHELL_WORDS.split_whitespace().any(|word| word == name)
                || self.shadowed(name)
                || self.progress.state.opaque(name, false))
    }

    fn shadowed(&self, name: &str) -> bool {
        let names = self.progress.ledger.units.iter().map(|unit| &unit.names);
        let defined = names
            .chain(self.progress.ledger.collecting())
            .flat_map(|names| names.defined.iter())
            .chain(self.progress.ledger.defined());
        self.progress.state.functions.contains_key(name)
            || self.progress.state.aliases.contains(name)
            || defined.into_iter().any(|(kind, defined)| {
                matches!(kind, Namespace::Function | Namespace::Alias) && may_be(defined, name)
            })
    }

    /// What `$(emulate)` prints, where the build knows: outside every
    /// function, in a shell no code has moved out of zsh's own mode.
    pub(in crate::compile) fn mode_printed(&self, word: &Word) -> Option<&'static str> {
        let text = word.text();
        let unquoted = text
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or(text);
        let inner = unquoted.strip_prefix("$(")?.strip_suffix(')')?;
        let known = substituted(self, inner)? == ["emulate"]
            && !self.progress.state.in_function()
            && self.emulation_is_zsh();
        known.then_some("zsh")
    }

    fn emulation_is_zsh(&self) -> bool {
        !self.sticky.emulation_changed
            && !self.progress.state.emulated()
            && self.progress.state.options.known()
            && !self.shadowed("emulate")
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
