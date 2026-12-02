use std::path::{Path, PathBuf};

use super::function_call;
use crate::compile::{Compiler, Cx, Mode, Origin, unique};
use crate::diag::Diagnostic;
use crate::eval::expand::{Env, Var};
use crate::syntax::quote;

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
        self.definition().0
    }

    fn recognizes(self, fingerprint: u64) -> bool {
        self.definition().1 == fingerprint
    }

    fn definition(self) -> (&'static str, u64) {
        match self {
            Self::AddPath => ("add_path", 0x2a20_51ac_049b_befa),
            Self::AddPluginPath => ("add_plugin_path", 0xc225_d977_0b51_6305),
            Self::AddPlugins => ("add_plugins", 0x8b6e_264c_e287_3e54),
            Self::AddFpath => ("add_fpath", 0x6d14_a6de_c586_6662),
            Self::HasCmd => ("has_cmd", 0x1b16_8d4d_4e28_aec0),
            Self::CachedEval => ("cached_eval", 0x238b_d9fa_ed4b_32a7),
            Self::OmzSource => ("_omz_source", 0xea92_6805_11a2_f97f),
            Self::Defer => ("defer", 0xa758_6708_26e4_ee04),
        }
    }

    pub(super) fn folds(self) -> bool {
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
        self.progress
            .state
            .functions
            .get(helper.name())
            .is_some_and(|function| helper.recognizes(function.fingerprint))
    }

    pub(in crate::compile) fn defer_ok(&mut self) -> bool {
        let Some(function) = self.progress.state.functions.get(Helper::Defer.name()) else {
            self.progress.diagnostics.warn(Diagnostic::DeferUndefined);
            return false;
        };
        if Helper::Defer.recognizes(function.fingerprint) {
            return true;
        }
        self.progress
            .diagnostics
            .warn(Diagnostic::DeferUnrecognized(function.fingerprint));
        false
    }
}

pub(in crate::compile) fn cached_eval(
    compiler: &mut Compiler,
    args: &[String],
    rewrite: bool,
    cx: &Cx,
) -> (Option<String>, bool) {
    if !compiler.helper_ok(Helper::CachedEval) {
        return (None, false);
    }
    let Some(argv) = compiler.static_args(args).filter(|argv| argv.len() >= 2) else {
        return (None, false);
    };
    let (name, command) = (&argv[0], &argv[1..]);
    match compiler.progress.state.command(&command[0]) {
        Some(Some(_)) => {}
        Some(None) => return (rewrite.then(|| ":\n".to_string()), false),
        None => return (None, false),
    }
    let Ok(output) = compiler
        .folder
        .run_cached(command, &compiler.progress.state)
    else {
        return (rewrite.then(|| ":\n".to_string()), false);
    };
    let Ok(script) = compiler.parse_generated(&output) else {
        compiler
            .progress
            .diagnostics
            .warn(Diagnostic::CachedEvalUnparsed(command.to_vec()));
        return (None, false);
    };
    if rewrite
        && !cx.analysis
        && let Some((file, functions)) = compiler.sticky.completions.take(&script)
    {
        for (function, line) in functions {
            let location = format!("{}:{line}", file.display());
            compiler.progress.origins.insert(function, location);
        }
        return (Some(":\n".to_string()), false);
    }
    let origin = match compiler.progress.state.var("DOTFILES_ZSH_CACHE") {
        Var::Scalar(cache) => Some(PathBuf::from(cache).join(format!("{name}.zsh"))),
        _ => None,
    };
    let place = origin.clone().unwrap_or_else(|| PathBuf::from(name));
    let wanted = compiler.inputs.deferral().eval(name);
    let text = compiler.deferred(wanted, &place, cx, |compiler, cx| {
        let text = match origin.as_deref() {
            Some(origin) => {
                let file = Cx {
                    mode: Mode::Function,
                    origin: Some(origin),
                    source: origin.to_str().map(Origin::File),
                    ..*cx
                };
                compiler.inline(&script, file, rewrite, false)
            }
            None => compiler.inline_generated(&script, Mode::Function, rewrite, cx, false),
        };
        text.map(|text| function_call(&text, command))
    });
    (text, false)
}

pub(in crate::compile) fn helper(
    compiler: &mut Compiler,
    helper: Helper,
    args: &[String],
    rewrite: bool,
) -> (Option<String>, bool) {
    let touched: &[&str] = match helper {
        Helper::AddPath => &["path"],
        Helper::AddPluginPath => &["zsh_plugin_path"],
        Helper::AddPlugins => &["plugins", "zsh_plugin_sources"],
        _ => &[],
    };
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
            for variable in touched {
                compiler.progress.state.forget(variable);
            }
            (None, false)
        }
    }
}

fn evaluate(compiler: &mut Compiler, helper: Helper, values: &[String]) -> Option<String> {
    let dirs: Vec<String> = values
        .iter()
        .filter(|dir| Path::new(dir).is_dir())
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
            Some(array_append("zsh_plugin_path", &dirs))
        }
        Helper::AddFpath => {
            let reversed: Vec<String> = dirs.iter().rev().cloned().collect();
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
            Some(text)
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
    let Var::Scalar(zsh) = compiler.progress.state.var("ZSH") else {
        return None;
    };
    let mut sources = Vec::new();
    let mut plugins = Vec::new();
    'specs: for spec in specs {
        let name = spec.rsplit(':').next().unwrap_or(spec);
        let command = spec.split(':').next().unwrap_or(spec);
        if compiler.progress.state.command(command)?.is_none() {
            continue;
        }
        for dir in &search {
            for file in [
                format!("{dir}/{name}/{name}.zsh"),
                format!("{dir}/{name}.zsh"),
            ] {
                if std::fs::File::open(&file)
                    .is_ok_and(|file| file.metadata().is_ok_and(|meta| meta.is_file()))
                {
                    sources.push(file);
                    continue 'specs;
                }
            }
        }
        if Path::new(&format!("{zsh}/plugins/{name}")).is_dir() {
            plugins.push(name.to_string());
        }
    }
    Some((sources, plugins))
}

fn append_unique(compiler: &mut Compiler, name: &str, values: &[String]) -> Option<()> {
    let current = match compiler.progress.state.var(name) {
        Var::Array(current) => current,
        Var::Unset => Vec::new(),
        _ => return None,
    };
    let next = unique(current.into_iter().chain(values.iter().cloned()).collect());
    compiler.progress.state.set(name, Var::Array(next));
    Some(())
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
