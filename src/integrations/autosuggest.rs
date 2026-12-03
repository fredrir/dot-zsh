//! zsh-autosuggestions wraps every widget the first time it starts, with an
//! `eval` per widget. The build starts a shell from the bundle, records what
//! that binding defines, and emits it as code that runs while the widgets and
//! the plugin's settings are what they were then; otherwise the plugin binds them.

use std::path::Path;

use crate::diag::{Declined, Error, Result};
use crate::exec::cache::{Cache, Key, Outcome};
use crate::exec::shell::{self, Startup};
use crate::syntax::quote;
use crate::syntax::script;

pub(crate) const BIND: &str = "_zsh_autosuggest_bind_widgets";

pub(crate) const PLACEHOLDER: &str = ": __dz_autosuggest\n";

const KEY: &str = include_str!("../../assets/autosuggest.zsh");

const HOOK: &str = include_str!("../../assets/capture.zsh");

const COUNTS: &str = "_ZSH_AUTOSUGGEST_BIND_COUNTS";

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Binding {
    key: String,
    functions: Vec<(String, String)>,
    widgets: Vec<(String, String)>,
    counts: Vec<(String, String)>,
}

impl Binding {
    fn parse(dump: &str) -> Result<Self, Declined> {
        let mut fields = dump.split('\0');
        let mut binding = Binding::default();
        loop {
            let (Some(table), Some(name), Some(value)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return Err(Declined::RecordIncomplete);
            };
            let pair = || (name.to_string(), value.to_string());
            match table {
                "end" => return Ok(binding),
                "key" => binding.key = value.to_string(),
                "functions" => binding.functions.push(pair()),
                "widgets" => binding.widgets.push(pair()),
                "counts" => binding.counts.push(pair()),
                "parameters" if name == COUNTS => {}
                "parameters" => return Err(Declined::BindingSets(name.to_string())),
                "removed" => {
                    return Err(Declined::BindingRemoves {
                        name: name.to_string(),
                        value: value.to_string(),
                    });
                }
                "unbound" => return Err(Declined::BindingDidNotRun),
                other => return Err(Declined::UnknownRecord(other.to_string())),
            }
        }
    }

    pub(crate) fn code(&self) -> Result<String, Declined> {
        let mut definitions = String::new();
        for (name, body) in &self.functions {
            if name.is_empty() || !name.bytes().all(quote::is_plain) {
                return Err(Declined::FunctionName(name.clone()));
            }
            definitions.push_str(&format!("{name}() {{\n{body}\n}}\n"));
        }
        let mut bindings = String::new();
        for (name, value) in &self.widgets {
            let widget = quote::word(name);
            let unbindable = || Declined::Widget {
                name: name.clone(),
                value: value.clone(),
            };
            let line = match value.split_once(':') {
                Some(("user", function)) => {
                    format!("zle -N -- {widget} {}\n", quote::word(function))
                }
                Some(("completion", rest)) => {
                    let (builtin, function) = rest.split_once(':').ok_or_else(unbindable)?;
                    format!(
                        "zle -C -- {widget} {} {}\n",
                        quote::word(builtin),
                        quote::word(function)
                    )
                }
                _ => return Err(unbindable()),
            };
            bindings.push_str(&line);
        }
        let counts: Vec<String> = self
            .counts
            .iter()
            .map(|(name, count)| format!("{} {}", quote::word(name), quote::word(count)))
            .collect();
        let code = format!(
            "{KEY}_dot_zsh_bound() {{\n\
             local REPLY\n\
             _dot_zsh_autosuggest_key\n\
             [[ $REPLY == {key} ]] || return 1\n\
             {definitions}{bindings}typeset -gA {COUNTS}=({counts})\n\
             }}\n\
             builtin functions -c {BIND} _dot_zsh_bind_widgets\n\
             {BIND}() {{\n\
             builtin functions -c _dot_zsh_bind_widgets {BIND}\n\
             builtin unfunction _dot_zsh_bind_widgets\n\
             _dot_zsh_bound\n\
             local bound=$?\n\
             builtin unfunction _dot_zsh_bound _dot_zsh_autosuggest_key\n\
             (( bound == 0 )) || {BIND} \"$@\"\n\
             }}\n",
            key = quote::ansi(&self.key),
            counts = counts.join(" "),
        );
        script::parse(&code).map_err(Declined::BindingCode)?;
        Ok(code)
    }
}

pub(crate) fn binding(
    cache: &mut Cache,
    launch: &shell::Launch,
    bundle: &Path,
    text: &str,
    record: bool,
    prepare: impl FnOnce() -> Result<()>,
) -> Result<Binding, Declined> {
    let hook = format!("{KEY}{HOOK}");
    let identity = [
        "autosuggest-binding".to_string(),
        format!("{:016x}", script::hash(text)),
        format!("{:016x}", script::hash(&hook)),
    ];
    let key = Key::new(&identity, launch.zsh, &launch.env);
    let dump = match record {
        true => cache
            .get_or_run(key, || -> Result<Outcome> {
                prepare()?;
                let scratch = tempfile::Builder::new()
                    .prefix("dot-zsh-autosuggest.")
                    .tempdir()
                    .map_err(Error::Scratch)?;
                let dump = shell::run(
                    launch,
                    scratch.path(),
                    &Startup::Bundle(&[], Some(bundle)),
                    &hook,
                    shell::TIMEOUT,
                )?;
                Ok(String::from_utf8(dump).map_err(|_| "record not UTF-8".to_string()))
            })
            .map_err(|error| Declined::Recording(error.to_string()))?,
        false => cache.get_or_run(key, || Err(Declined::NotRecorded))?,
    };
    Binding::parse(&dump.map_err(Declined::Recording)?)
}

#[cfg(test)]
#[path = "../../tests/unit/integrations/autosuggest_tests.rs"]
mod tests;
