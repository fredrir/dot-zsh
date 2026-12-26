use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use super::{function_call, unfollowed};
use crate::compile::{Compiler, Cx, HELPERS, Mode, Origin, unique};
use crate::diag::{Diagnostic, Unknowable};
use crate::eval::expand::{self, Env, Var};
use crate::exec::{cache, observe};
use crate::syntax::script::{self, Script};
use crate::syntax::{Command, List, Word, quote, walk};

const OMZ_SOURCE: u64 = 0x6f4a_075e_829d_c6e7;

const EVAL_CACHE: &str = "${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/eval";

pub(in crate::compile) const BUNDLED_DEFER: &str = "_dot_zsh_defer";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::compile) enum Helper {
    AddPath,
    AddPluginPath,
    AddPlugins,
    AddFpath,
    HasCmd,
    CachedEval,
    OmzSource,
    Defer,
}

impl Helper {
    const ALL: [Self; 8] = [
        Self::AddPath,
        Self::AddPluginPath,
        Self::AddPlugins,
        Self::AddFpath,
        Self::HasCmd,
        Self::CachedEval,
        Self::OmzSource,
        Self::Defer,
    ];

    pub(in crate::compile) fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|helper| helper.name() == name)
    }

    fn name(self) -> &'static str {
        match self {
            Self::AddPath => "add_path",
            Self::AddPluginPath => "add_plugin_path",
            Self::AddPlugins => "add_plugins",
            Self::AddFpath => "add_fpath",
            Self::HasCmd => "has_cmd",
            Self::CachedEval => "cached_eval",
            Self::OmzSource => "_omz_source",
            Self::Defer => "defer",
        }
    }

    fn recognizes(self, fingerprint: u64) -> bool {
        match self {
            Self::OmzSource => fingerprint == OMZ_SOURCE,
            _ => shipped().get(self.name()) == Some(&fingerprint),
        }
    }

    pub(in crate::compile) fn folds(self) -> bool {
        match self {
            Self::AddPath
            | Self::AddPluginPath
            | Self::AddPlugins
            | Self::AddFpath
            | Self::CachedEval
            | Self::OmzSource => true,
            Self::HasCmd | Self::Defer => false,
        }
    }

    pub(in crate::compile) fn assigns(self) -> &'static [&'static str] {
        match self {
            Self::AddPath => &["path"],
            Self::AddFpath => &["fpath"],
            Self::AddPluginPath => &["zsh_plugin_path"],
            Self::AddPlugins => &["plugins", "zsh_plugin_sources"],
            Self::HasCmd | Self::CachedEval | Self::OmzSource | Self::Defer => &[],
        }
    }
}

impl Compiler {
    pub(in crate::compile) fn helper_ok(&mut self, helper: Helper) -> bool {
        let Some(function) = self.progress.state.functions.get(helper.name()) else {
            return false;
        };
        if helper.recognizes(function.fingerprint) {
            return true;
        }
        self.progress
            .diagnostics
            .warn(Diagnostic::UnrecognizedHelper {
                name: helper.name().to_string(),
                fingerprint: function.fingerprint,
            });
        false
    }

    pub(in crate::compile) fn helper_matches(&self, helper: Helper) -> bool {
        let state = &self.progress.state;
        state.functions.get(helper.name()).is_some_and(|function| {
            helper.recognizes(function.fingerprint) && state.follows(function)
        })
    }

    pub(in crate::compile) fn defer_ok(&mut self) -> bool {
        let Some(function) = self.progress.state.functions.get(Helper::Defer.name()) else {
            return true;
        };
        if Helper::Defer.recognizes(function.fingerprint) {
            return true;
        }
        self.progress
            .diagnostics
            .warn(Diagnostic::DeferUnrecognized(function.fingerprint));
        false
    }

    pub(in crate::compile) fn defer_command(&self) -> &'static str {
        match self.helper_matches(Helper::Defer) {
            true => Helper::Defer.name(),
            false => BUNDLED_DEFER,
        }
    }
}

pub(in crate::compile) fn bundled_queue() -> &'static str {
    static QUEUE: LazyLock<String> = LazyLock::new(|| {
        let start = HELPERS
            .find("typeset -ga _defer_queue")
            .unwrap_or(HELPERS.len());
        HELPERS[start..]
            .replace("_defer_", &format!("{BUNDLED_DEFER}_"))
            .replace("\ndefer() {", &format!("\n{BUNDLED_DEFER}() {{"))
    });
    &QUEUE
}

fn shipped() -> &'static BTreeMap<String, u64> {
    static SHIPPED: LazyLock<BTreeMap<String, u64>> = LazyLock::new(|| {
        Script::parse(HELPERS.to_string())
            .map(|script| definitions(&script.program.lists))
            .unwrap_or_default()
    });
    &SHIPPED
}

fn definitions(lists: &[List]) -> BTreeMap<String, u64> {
    lists
        .iter()
        .filter_map(|list| match walk::sole(list) {
            Some(Command::Function(node)) if !node.is_anonymous() => Some(node),
            _ => None,
        })
        .flat_map(|node| {
            node.names
                .iter()
                .map(|name| (name.text().to_string(), node.fingerprint()))
        })
        .collect()
}

pub(in crate::compile) fn cached_eval(
    compiler: &mut Compiler,
    args: &[Word],
    rewrite: bool,
    cx: &Cx,
) -> (Option<String>, bool) {
    if !compiler.helper_ok(Helper::CachedEval) {
        return unfollowed(compiler);
    }
    let Some(argv) = compiler.static_args(args).filter(|argv| argv.len() >= 2) else {
        return unfollowed(compiler);
    };
    let (name, command) = (&argv[0], &argv[1..]);
    if compiler.not_the_program(&command[0]) {
        return unfollowed(compiler);
    }
    let state = &compiler.progress.state;
    let shadowed = !command[0].contains('/') && state.listed(&command[0]).flatten().is_none();
    match compiler.progress.state.command(&command[0]) {
        Some(Some(_)) if shadowed => return unfollowed(compiler),
        Some(Some(_)) if compiler.progress.state.exports_known() => {}
        Some(None) => return (rewrite.then(|| ":\n".to_string()), false),
        None if !command[0].contains('/') => return unsearched(compiler),
        _ => return unfollowed(compiler),
    }
    let output = match compiler
        .folder
        .run_cached(command, &compiler.progress.state)
    {
        Ok(Ok(output)) => output,
        Ok(Err(failure)) => match cache::unheld(&failure) {
            Some(reason) => {
                let command = command.to_vec();
                let unheld = Diagnostic::CachedEvalUnheld { command, reason };
                compiler.progress.diagnostics.warn(unheld);
                return unfollowed(compiler);
            }
            None => return (rewrite.then(|| ":\n".to_string()), false),
        },
        Err(_) => return unfollowed(compiler),
    };
    let Ok(script) = Script::parse(output) else {
        compiler
            .progress
            .diagnostics
            .warn(Diagnostic::CachedEvalUnparsed(command.to_vec()));
        return unfollowed(compiler);
    };
    if rewrite
        && !cx.analysis
        && compiler.bound_by_compinit(&script, cx)
        && let Some((file, functions)) = compiler.progress.completions.take(&script)
    {
        for (function, line) in functions {
            let location = format!("{}:{line}", file.display());
            compiler.progress.origins.insert(function, location);
        }
        return (Some(":\n".to_string()), false);
    }
    let file = |dir: String| PathBuf::from(dir).join(format!("{name}.zsh"));
    let state = &compiler.progress.state;
    let cache = script::word(EVAL_CACHE);
    let origin = expand::arg(&cache, state).map(file);
    let reported = origin.clone().or_else(|| {
        compiler
            .inputs
            .resolve(&cache, state, expand::arg)
            .map(file)
    });
    let place = reported.clone().unwrap_or_else(|| PathBuf::from(name));
    let wanted = compiler.inputs.deferral().eval(name);
    let text = compiler.deferred(wanted, &place, cx, |compiler, cx| {
        let source = reported.as_deref().and_then(Path::to_str);
        let text = match (origin.as_deref(), source) {
            (None, None) => compiler.inline_generated(&script, Mode::Function, rewrite, cx, false),
            (origin, source) => {
                let file = Cx {
                    mode: Mode::Function,
                    origin,
                    source: source.map(Origin::File),
                    ..*cx
                };
                compiler.inline(&script, file, rewrite, false)
            }
        };
        text.map(|text| function_call(&text, command))
    });
    (text, false)
}

// the command is looked up on a search path the build does not know
fn unsearched(compiler: &mut Compiler) -> (Option<String>, bool) {
    let reason = Unknowable::Parameter("PATH".into());
    compiler.lose(Helper::CachedEval.name(), reason);
    unfollowed(compiler)
}

pub(in crate::compile) fn helper(
    compiler: &mut Compiler,
    helper: Helper,
    args: &[Word],
    rewrite: bool,
) -> (Option<String>, bool) {
    let result = if compiler.helper_ok(helper) {
        compiler
            .static_args(args)
            .and_then(|values| evaluate(compiler, helper, &values))
    } else {
        None
    };
    match result {
        Some(text) => (rewrite.then_some(text), false),
        None => {
            for variable in helper.assigns() {
                compiler.progress.state.forget(variable);
            }
            (None, false)
        }
    }
}

fn evaluate(compiler: &mut Compiler, helper: Helper, values: &[String]) -> Option<String> {
    let dirs: Vec<String> = values
        .iter()
        .filter(|dir| observe::is_dir(Path::new(dir)))
        .cloned()
        .collect();
    match helper {
        Helper::AddPath => {
            let paths: Vec<PathBuf> = dirs.iter().map(PathBuf::from).collect();
            compiler.progress.state.prepend_path(&paths);
            Some(if dirs.is_empty() {
                ":\n".to_string()
            } else {
                format!("path=({} \"${{path[@]}}\")\n", words(&dirs))
            })
        }
        Helper::AddPluginPath => {
            append_unique(compiler, "zsh_plugin_path", &dirs)?;
            Some(statement(array_append("zsh_plugin_path", &dirs)))
        }
        Helper::AddFpath => {
            let reversed: Vec<String> = dirs.iter().rev().cloned().collect();
            prepend_unique(compiler, "fpath", &reversed);
            Some(if dirs.is_empty() {
                ":\n".to_string()
            } else {
                format!("fpath=({} \"${{fpath[@]}}\")\n", words(&reversed))
            })
        }
        Helper::AddPlugins => {
            let (sources, plugins) = plugins(compiler, values)?;
            append_unique(compiler, "zsh_plugin_sources", &sources)?;
            append_unique(compiler, "plugins", &plugins)?;
            let text =
                array_append("zsh_plugin_sources", &sources) + &array_append("plugins", &plugins);
            Some(statement(text))
        }
        _ => None,
    }
}

fn plugins(compiler: &Compiler, specs: &[String]) -> Option<(Vec<String>, Vec<String>)> {
    let search = match compiler.progress.state.var("zsh_plugin_path") {
        Var::Array(dirs) => dirs,
        Var::Unset => Vec::new(),
        _ => return None,
    };
    let zsh = match compiler.progress.state.var("ZSH") {
        Var::Scalar(zsh) => Some(Some(zsh).filter(|zsh| !zsh.is_empty())),
        Var::Unset => Some(None),
        _ => None,
    };
    let mut sources = Vec::new();
    let mut plugins = Vec::new();
    'specs: for spec in specs {
        let name = spec.rsplit(':').next().unwrap_or(spec);
        let command = spec.split(':').next().unwrap_or(spec);
        if compiler.progress.state.listed(command)?.is_none() {
            continue;
        }
        for dir in &search {
            for file in [
                format!("{dir}/{name}/{name}.zsh"),
                format!("{dir}/{name}.zsh"),
            ] {
                if observe::opens(Path::new(&file)) {
                    sources.push(file);
                    continue 'specs;
                }
            }
        }
        if zsh
            .as_ref()?
            .as_ref()
            .is_some_and(|zsh| observe::is_dir(Path::new(&format!("{zsh}/plugins/{name}"))))
        {
            plugins.push(name.to_string());
        }
    }
    Some((sources, plugins))
}

fn append_unique(compiler: &mut Compiler, name: &str, values: &[String]) -> Option<()> {
    let current = match compiler.progress.state.var(name) {
        _ if values.is_empty() => return Some(()),
        Var::Array(current) => current,
        Var::Scalar(current) => vec![current],
        Var::Unset => Vec::new(),
        Var::Unknown => return None,
    };
    let next = unique(current.into_iter().chain(values.iter().cloned()).collect());
    compiler.progress.state.set(name, Var::Array(next));
    Some(())
}

fn prepend_unique(compiler: &mut Compiler, name: &str, values: &[String]) {
    let next = match compiler.progress.state.var(name) {
        Var::Array(current) => Var::Array(unique(values.iter().cloned().chain(current).collect())),
        Var::Unset => Var::Array(unique(values.to_vec())),
        _ => Var::Unknown,
    };
    compiler.progress.state.set(name, next);
}

fn statement(text: String) -> String {
    match text.is_empty() {
        true => ":\n".to_string(),
        false => text,
    }
}

fn array_append(name: &str, values: &[String]) -> String {
    if values.is_empty() {
        return String::new();
    }
    format!("{name}+=({})\n", words(values))
}

fn words(values: &[String]) -> String {
    values
        .iter()
        .map(|value| quote::word(value))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
#[path = "../../../tests/unit/compile/rules/helpers_tests.rs"]
mod tests;
