//! What zsh builtins, the functions zsh ships and word expansions change, as ledger names.

use crate::syntax::{Command, Cond, For, ForList, Plain, Redirect, Word};

use super::ledger::{
    ANY, COMPS, Key, Namespace, Touch, assigned, expansion_assigned, loop_assigned, matching,
    option_arguments, options, static_name,
};
use super::modules;
use crate::eval::options::letter_option;
use crate::syntax::known::Known;
use crate::syntax::script;
use crate::syntax::walk::{self, option_name};

pub(super) fn table_touches(command: Known, values: &[String], flags: &str) -> Vec<(Touch, Key)> {
    let define = |kind: Namespace, name: &str| (Touch::Define, (kind, static_name(name)));
    let operands = values
        .iter()
        .map(String::as_str)
        .filter(|value| !value.starts_with(['-', '+']));
    let matched = |kind: Namespace, pattern: &str| (Touch::Define, (kind, matching(pattern)));
    match command {
        Known::Unfunction if flags.contains('m') => operands
            .map(|pattern| matched(Namespace::Function, pattern))
            .collect(),
        Known::Unset if flags.contains('m') => {
            let kind = match flags.contains('f') {
                true => Namespace::Function,
                false => Namespace::Var,
            };
            operands.map(|pattern| matched(kind, pattern)).collect()
        }
        Known::Unfunction => operands
            .map(|name| define(Namespace::Function, name))
            .collect(),
        Known::Unset if flags.contains('f') => operands
            .map(|name| define(Namespace::Function, name))
            .collect(),
        Known::Unset => operands
            .map(|name| (Touch::Define, assigned(name)))
            .collect(),
        Known::Setopt | Known::Unsetopt if flags.contains('m') => {
            vec![define(Namespace::Option, ANY)]
        }
        Known::Setopt | Known::Unsetopt => operands
            .map(|option| define(Namespace::Option, &option_name(option)))
            .collect(),
        Known::Set => set_touches(values),
        Known::Emulate => vec![define(Namespace::Option, ANY)],
        Known::Autoload if flags.contains('X') => Vec::new(),
        Known::Autoload => {
            let loads = values
                .iter()
                .any(|value| value.starts_with('+') && value.contains('X'));
            let searched = loads.then(|| (Touch::Call, (Namespace::Var, "fpath".to_string())));
            operands
                .map(|name| define(Namespace::Function, name))
                .chain(searched)
                .collect()
        }
        Known::Trap => trap_touches(values),
        Known::Disable | Known::Enable => {
            let kind = match () {
                () if flags.contains(['a', 's']) => Namespace::Alias,
                () if flags.contains('f') => Namespace::Function,
                () if flags.contains(['p', 'r']) => return vec![define(Namespace::Option, ANY)],
                () => return vec![define(Namespace::Setting, "builtins")],
            };
            match flags.contains('m') {
                true => operands.map(|pattern| matched(kind, pattern)).collect(),
                false => operands.map(|name| define(kind, name)).collect(),
            }
        }
        Known::Compinit => compinit_touches(),
        _ => Vec::new(),
    }
}

// a signal's trap is the function `TRAPNAME`, whichever way it is set
fn trap_touches(values: &[String]) -> Vec<(Touch, Key)> {
    let traps = || (Namespace::Function, matching("TRAP*"));
    let operands: Vec<&String> = values
        .iter()
        .filter(|value| !value.starts_with('-') || value.as_str() == "-")
        .collect();
    let trap = |signal: &&String| {
        let name = signal.trim_start_matches("SIG");
        let named = name.starts_with(|c: char| c.is_ascii_uppercase())
            && name
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        match named {
            true => (Touch::Define, (Namespace::Function, format!("TRAP{name}"))),
            false => (Touch::Define, traps()),
        }
    };
    match operands.split_first() {
        Some((_, signals)) if !signals.is_empty() => signals.iter().map(trap).collect(),
        _ => vec![(Touch::Call, traps())],
    }
}

pub(super) fn builtin_touches(
    name: &str,
    values: &[String],
    flags: &str,
) -> Option<Vec<(Touch, Key)>> {
    let mut touches = modelled(name, values, flags)?;
    touches.extend(modules::builtin_reads(name));
    Some(touches)
}

fn modelled(name: &str, values: &[String], flags: &str) -> Option<Vec<(Touch, Key)>> {
    let assign = |name: &str| (Touch::Define, assigned(name));
    let operands: Vec<&str> = values
        .iter()
        .map(String::as_str)
        .filter(|value| !value.starts_with(['-', '+']))
        .collect();
    let argument =
        |takes: &'static str, letter: char| option_arguments(values, takes, letter).map(assign);
    let named = |names: &[&str]| names.iter().map(|name| assign(name)).collect::<Vec<_>>();
    if let Some(touches) = settings(name, values, flags).or_else(|| hashed(name, &operands, flags))
    {
        return Some(touches);
    }
    Some(match name {
        "vared" | "getln" | "zuntie" => named(&operands),
        "shift" => operands
            .iter()
            .filter(|operand| !operand.bytes().all(|byte| byte.is_ascii_digit()))
            .map(|name| assign(name))
            .collect(),
        "dirs" => named(&["dirstack"]),
        "cd" | "chdir" | "pushd" | "popd" => {
            let mut out = named(&["PWD", "OLDPWD", "dirstack"]);
            if !flags.contains('q') {
                out.extend(unknown_calls());
            }
            out
        }
        "r" => unknown(),
        "fc" if flags.contains('e') => unknown(),
        "fc" if flags.contains(['p', 'P']) => named(&["HISTFILE", "HISTSIZE", "SAVEHIST"]),
        "private" => declare_touches(values),
        "zformat" => argument("fa", 'f').chain(argument("fa", 'a')).collect(),
        "zregexparse" => named(operands.get(..2).unwrap_or(&operands)),
        "strftime" => argument("s", 's').collect(),
        "sysread" => {
            let (found, rest) = options(values, "cost", "");
            found
                .iter()
                .filter(|(letter, _)| *letter == 'c')
                .filter_map(|(_, argument)| *argument)
                .chain([rest.first().copied().unwrap_or("REPLY")])
                .map(assign)
                .collect()
        }
        "syswrite" => argument("co", 'c').collect(),
        "sysopen" => argument("umo", 'u').collect(),
        "syserror" => argument("ep", 'e').collect(),
        "zsystem" => argument("ft", 'f').collect(),
        "zselect" => {
            let targets: Vec<_> = argument("aArtw", 'a')
                .chain(argument("aArtw", 'A'))
                .collect();
            match targets.is_empty() {
                true => named(&["reply"]),
                false => targets,
            }
        }
        "zstat" | "stat" => argument("AHf", 'A').chain(argument("AHf", 'H')).collect(),
        "pcre_match" => argument("van", 'v')
            .chain(argument("van", 'a'))
            .chain(named(&["MATCH", "match"]))
            .collect(),
        "ztcp" | "zsocket" => named(&["REPLY"]),
        "zpty" if flags.contains('r') => named(operands.get(1..2).unwrap_or_default()),
        "zgetattr" => named(operands.get(2..3).unwrap_or_default()),
        "zlistattr" => named(operands.get(1..2).unwrap_or_default()),
        "ztie" => operands
            .last()
            .map(|name| assign(name))
            .into_iter()
            .collect(),
        _ => {
            let mut touches = shipped_function_touches(name, &operands)?;
            touches.push((Touch::Call, (Namespace::Function, name.to_string())));
            touches
        }
    })
}

// builtins that set or go by what the shell keeps outside its parameters, and a few that
// read parameters the words do not name
fn settings(name: &str, values: &[String], flags: &str) -> Option<Vec<(Touch, Key)>> {
    let read = |name: &str| (Touch::Call, (Namespace::Var, name.to_string()));
    let set = |name: &str| (Touch::Define, assigned(name));
    let setting = |name: &str| (Namespace::Setting, name.to_string());
    let bare = values.iter().all(|value| value.starts_with(['-', '+']));
    Some(match name {
        "umask" if bare => vec![(Touch::Call, setting("umask"))],
        "umask" => vec![(Touch::Define, setting("umask"))],
        "limit" | "ulimit" | "unlimit" => vec![(Touch::Define, setting("limits"))],
        "kill" => vec![(Touch::Call, (Namespace::Function, matching("TRAP*")))],
        "echoti" => vec![read("terminfo")],
        "echotc" => vec![read("termcap")],
        "history" => vec![read("history")],
        "fc" if flags.contains(['R', 'W', 'A']) => {
            let file = ["HISTFILE", "HISTSIZE", "SAVEHIST", "history"].map(read);
            let loaded = flags.contains('R').then(|| set("history"));
            file.into_iter().chain(loaded).collect()
        }
        "fc" if flags.contains('l') => vec![read("history")],
        "sched" if bare => vec![read("zsh_scheduled_events")],
        "sched" => vec![read("zsh_scheduled_events"), set("zsh_scheduled_events")],
        "compctl" => vec![(Touch::Define, (Namespace::Completion, ANY.to_string()))],
        "zmodload" => modules::zmodload(values, flags),
        _ => return None,
    })
}

// the tables `hash` and `functions` keep: named directories, commands, functions
fn hashed(name: &str, operands: &[&str], flags: &str) -> Option<Vec<(Touch, Key)>> {
    let assign = |name: &str| (Touch::Define, assigned(name));
    let named = |names: &[&str]| names.iter().map(|name| assign(name)).collect::<Vec<_>>();
    let read = |name: &str| (Touch::Call, (Namespace::Var, name.to_string()));
    let define = |kind: Namespace, name: &str| (Touch::Define, (kind, name.to_string()));
    let defines = |kind: Namespace, names: &[&str]| {
        names
            .iter()
            .map(|name| (Touch::Define, (kind, static_name(name))))
            .collect::<Vec<_>>()
    };
    Some(match name {
        "hash" if flags.contains('d') && operands.is_empty() && !flags.contains('r') => {
            vec![read("nameddirs")]
        }
        "hash" | "unhash" if flags.contains('d') => named(&["nameddirs"]),
        "hash" if flags.contains('f') => vec![define(Namespace::Function, ANY)],
        "hash" | "rehash" if operands.is_empty() || flags.contains('r') => {
            vec![read("path"), assign("path")]
        }
        "hash" if operands.iter().any(|operand| operand.contains('=')) => named(&["path"]),
        "hash" => vec![read("path")],
        "unhash" if flags.contains('f') => defines(Namespace::Function, operands),
        "unhash" if flags.contains(['a', 's']) => defines(Namespace::Alias, operands),
        "unhash" => named(&["path"]),
        "functions" if flags.contains('c') => {
            let copied = operands.first().into_iter();
            let copied = copied.map(|old| (Touch::Call, (Namespace::Function, static_name(old))));
            let copies = defines(Namespace::Function, operands.get(1..).unwrap_or_default());
            copied.chain(copies).collect()
        }
        "functions" if flags.contains(['u', 'U']) => defines(Namespace::Function, operands),
        "functions" if flags.contains('M') => named(operands.get(..1).unwrap_or_default()),

        _ => return None,
    })
}

// `let` reads each word as arithmetic, which may assign
pub(super) fn let_touches(expression: &str) -> Vec<(Touch, Key)> {
    let assigned = expression_assigned(expression);
    let mut out = parameter_reads(expression, true);
    out.extend(value_touches(expression));
    out.extend(
        assigned
            .iter()
            .map(|name| (Touch::Define, self::assigned(name))),
    );
    out
}

fn shipped_function_touches(name: &str, operands: &[&str]) -> Option<Vec<(Touch, Key)>> {
    let define = |kind: Namespace, name: &str| (Touch::Define, (kind, static_name(name)));
    Some(match name {
        "is-at-least" | "zrecompile" | "compaudit" => Vec::new(),
        "regexp-replace" => {
            let target = operands.first().map(|name| (Touch::Define, assigned(name)));
            let replacement = operands
                .get(2)
                .map(|text| text_touches(&script::word(text)));
            target
                .into_iter()
                .chain(replacement.into_iter().flatten())
                .collect()
        }
        "bashcompinit" => ["_bash_complete", "compgen", "complete", "bashcompinit"]
            .iter()
            .map(|name| define(Namespace::Function, name))
            .collect(),
        "colors" => [
            "color",
            "colour",
            "reset_color",
            "bold_color",
            "fg",
            "fg_bold",
            "fg_no_bold",
            "bg",
            "bg_bold",
            "bg_no_bold",
        ]
        .iter()
        .map(|name| (Touch::Define, assigned(name)))
        .collect(),
        "add-zle-hook-widget" => {
            let hook = operands
                .first()
                .map_or(ANY, |hook| hook.trim_start_matches("zle-"));
            let hook = match static_name(hook).as_str() {
                ANY => ANY.to_string(),
                hook => format!("zle-{hook}"),
            };
            vec![
                define(Namespace::Widget, &hook),
                define(Namespace::Zstyle, &format!("{hook} widgets")),
                define(Namespace::Zstyle, "zle-hook types"),
                define(Namespace::Function, &format!("azhw:{hook}")),
            ]
        }
        "select-word-style" => {
            const WIDGETS: &[&str] = &[
                "backward-kill-word",
                "backward-word",
                "capitalize-word",
                "down-case-word",
                "forward-word",
                "kill-word",
                "transpose-words",
                "up-case-word",
            ];
            let styles = ["word-chars", "skip-whitespace-first", "word-style"]
                .map(|style| define(Namespace::Zstyle, &format!(":zle:* {style}")));
            let widgets = WIDGETS.iter().flat_map(|widget| {
                [
                    define(Namespace::Widget, widget),
                    define(Namespace::Function, &format!("{widget}-match")),
                ]
            });
            styles.into_iter().chain(widgets).collect()
        }
        _ => return None,
    })
}

pub(super) fn set_touches(values: &[String]) -> Vec<(Touch, Key)> {
    let option = |name: &str| (Touch::Define, (Namespace::Option, option_name(name)));
    let mut out = Vec::new();
    let mut rest = values.iter();
    while let Some(value) = rest.next() {
        match value.as_str() {
            "-o" | "+o" => out.extend(rest.next().map(|name| option(name))),
            "-A" | "+A" => {
                out.extend(rest.next().map(|name| (Touch::Define, assigned(name))));
                break;
            }
            flags if flags.len() > 1 && flags != "--" && flags.starts_with(['-', '+']) => {
                out.extend(
                    flags
                        .chars()
                        .skip(1)
                        .map(|letter| option(letter_option(letter).unwrap_or(ANY))),
                );
            }
            _ => break,
        }
    }
    out
}

pub(super) fn declare_touches(values: &[String]) -> Vec<(Touch, Key)> {
    let flags: String = values
        .iter()
        .filter(|value| value.starts_with(['-', '+']))
        .flat_map(|value| value.chars().skip(1))
        .collect();
    let operands = values
        .iter()
        .map(String::as_str)
        .filter(|value| !value.starts_with(['-', '+']));
    let assign = |operand: &str| {
        let name = operand.split_once('=').map_or(operand, |(name, _)| name);
        (Touch::Define, assigned(name))
    };
    match () {
        () if flags.contains('f') && flags.contains(['u', 'U']) => operands
            .map(|operand| (Touch::Define, (Namespace::Function, static_name(operand))))
            .collect(),
        () if flags.contains('f') => Vec::new(),
        () if flags.contains('m') => vec![(Touch::Define, (Namespace::Var, ANY.to_string()))],
        () if flags.contains('p') => operands
            .filter(|operand| operand.contains('='))
            .map(assign)
            .collect(),
        () => operands.map(assign).collect(),
    }
}

// compinit as zsh ships it: the dump it reads holds only these tables, autoloads and bindings.
// It finds its functions on `fpath`, makes the completion widgets, binds the keys of the
// functions zsh ships with a key, and moves Tab to `complete-word` when the `completer` style
// has `_expand`
pub(super) fn compinit_touches() -> Vec<(Touch, Key)> {
    const WIDGETS: &[&str] = &[
        "complete-word",
        "delete-char-or-list",
        "expand-or-complete",
        "expand-or-complete-prefix",
        "list-choices",
        "menu-complete",
        "menu-expand-or-complete",
        "reverse-menu-complete",
        "menu-select",
        "_bash_complete-word",
        "_bash_list-choices",
        "_complete_debug",
        "_complete_help",
        "_complete_tag",
        "_correct_filename",
        "_correct_word",
        "_expand_alias",
        "_expand_word",
        "_history-complete-newer",
        "_history-complete-older",
        "_list_expansions",
        "_most_recent_file",
        "_next_tags",
        "_read_comp",
    ];
    const KEYS: &[&str] = &[
        "^I", "^X^R", "^X?", "^XC", "^Xa", "^Xc", "^Xd", "^Xe", "^Xh", "^Xm", "^Xn", "^Xt", "^X~",
        "^[,", "^[/", "^[~",
    ];
    let widgets = WIDGETS
        .iter()
        .map(|name| (Touch::Define, (Namespace::Widget, (*name).to_string())));
    let keys = KEYS
        .iter()
        .map(|key| (Touch::Define, (Namespace::Bindkey, format!("main {key}"))));
    let read = [
        (Namespace::Var, "fpath".to_string()),
        (Namespace::Zstyle, ":completion: completer".to_string()),
        (Namespace::Bindkey, "main ^I".to_string()),
        (Namespace::Widget, "menu-select".to_string()),
    ];
    let read = read.into_iter().map(|key| (Touch::Call, key));
    compinit_tables()
        .into_iter()
        .chain(widgets)
        .chain(keys)
        .chain(read)
        .collect()
}

fn compinit_tables() -> Vec<(Touch, Key)> {
    const VARS: &[&str] = &[
        "_comps",
        "_services",
        "_patcomps",
        "_postpatcomps",
        "_compautos",
        "_comp_assocs",
        "_lastcomp",
        "_comp_dumpfile",
        "_comp_options",
        "_comp_setup",
        "_comp_secure",
        "compprefuncs",
        "comppostfuncs",
    ];
    const FUNCTIONS: &[&str] = &[
        "compdef",
        "compinit",
        "compaudit",
        "compdump",
        "compinstall",
    ];
    let vars = VARS
        .iter()
        .map(|name| (Touch::Define, (Namespace::Var, (*name).to_string())));
    let functions = FUNCTIONS
        .iter()
        .map(|name| (Touch::Define, (Namespace::Function, (*name).to_string())));
    vars.chain(functions).collect()
}

pub(super) fn unknown() -> Vec<(Touch, Key)> {
    let any = |kind| (Touch::Define, (kind, ANY.to_string()));
    let mut out = vec![
        any(Namespace::Alias),
        (Touch::Define, (Namespace::Bindkey, format!("{ANY} {ANY}"))),
        any(Namespace::Completion),
        any(Namespace::Exported),
        any(Namespace::Function),
        any(Namespace::Module),
        any(Namespace::Option),
        any(Namespace::Setting),
        any(Namespace::Var),
        any(Namespace::Widget),
        any(Namespace::Zstyle),
    ];
    out.extend(unknown_calls());
    out
}

pub(super) fn unknown_calls() -> Vec<(Touch, Key)> {
    vec![
        (Touch::Call, (Namespace::Exported, ANY.to_string())),
        (Touch::Call, (Namespace::Function, ANY.to_string())),
        (Touch::Call, (Namespace::Var, ANY.to_string())),
    ]
}

// `command -v` and `command -V` ask what a name is
pub(super) fn asks(values: &[String]) -> bool {
    values
        .first()
        .is_some_and(|flag| flag.starts_with('-') && flag.contains(['v', 'V']))
}

// builtins that print or test what a name stands for read it
pub(super) fn named_reads(name: &str, values: &[String]) -> Vec<(Touch, Key)> {
    let flags: String = values
        .iter()
        .filter(|value| value.starts_with(['-', '+']))
        .flat_map(|value| value.chars().skip(1))
        .collect();
    let operands: Vec<&str> = values
        .iter()
        .map(String::as_str)
        .filter(|value| !value.starts_with(['-', '+']))
        .collect();
    let read = |name: String| (Touch::Call, (Namespace::Var, name));
    let listed = |table: &str, names: &[&str]| -> Vec<(Touch, Key)> {
        match names.is_empty() || flags.contains('m') {
            true => vec![read(table.to_string())],
            false => names
                .iter()
                .map(|name| read(format!("{table}[{name}]")))
                .collect(),
        }
    };
    let whole = |names: &[&str]| -> Vec<(Touch, Key)> {
        match names.is_empty() || flags.contains('m') {
            true => vec![read(ANY.to_string())],
            false => names.iter().map(|name| read(static_name(name))).collect(),
        }
    };
    let plain: Vec<&str> = operands
        .iter()
        .copied()
        .filter(|operand| !operand.contains('='))
        .collect();
    let numeric = matches!(name, "integer" | "float") || flags.contains(['i', 'E', 'F']);
    match name {
        "whence" | "type" | "which" | "where" => named(&listed, &operands),
        "command" if asks(values) => named(&listed, &operands),
        "functions" if !flags.contains(['c', 'u', 'U']) => listed("functions", &operands),
        "alias" => match plain.is_empty() && !operands.is_empty() {
            true => Vec::new(),
            false => listed("aliases", &plain),
        },
        "zle" if flags.contains('l') => listed("widgets", &operands),
        "set" if values.is_empty() => whole(&[]),
        "setopt" | "unsetopt" if values.is_empty() => vec![read("options".to_string())],
        "set" if operands.is_empty() && flags == "o" => vec![read("options".to_string())],
        "pwd" => vec![read("PWD".to_string())],
        "typeset" | "declare" | "local" | "export" | "readonly" | "integer" | "float"
        | "private" => {
            let mut out = match () {
                () if flags.contains('f') && !flags.contains(['u', 'U']) => {
                    listed("functions", &operands)
                }
                () if flags.contains('f') => Vec::new(),
                () if flags.contains('p') || operands.is_empty() => whole(&plain),
                () => Vec::new(),
            };
            let values = operands
                .iter()
                .filter_map(|operand| operand.split_once('='));
            out.extend(
                values
                    .filter(|_| numeric)
                    .flat_map(|(_, value)| parameter_reads(value, true)),
            );
            out
        }
        _ => Vec::new(),
    }
}

type Listed<'a> = &'a dyn Fn(&str, &[&str]) -> Vec<(Touch, Key)>;

fn named(listed: Listed, names: &[&str]) -> Vec<(Touch, Key)> {
    let mut out = listed("functions", names);
    out.extend(listed("aliases", names));
    out.push((Touch::Call, (Namespace::Var, "path".to_string())));
    out
}

pub(super) fn redirect_touches(redirects: &[Redirect]) -> Vec<(Touch, Key)> {
    redirects
        .iter()
        .filter_map(|redirect| redirect.variable.as_ref())
        .map(|variable| (Touch::Define, assigned(variable.text())))
        .collect()
}

// glob qualifiers and `(e)` run code
pub(super) fn text_touches(word: &Word) -> Vec<(Touch, Key)> {
    let text = word.text();
    if runs_code(text) {
        return unknown();
    }
    let matched = match_references(text).into_iter().map(str::to_string);
    let arithmetic = text.contains("((") || text.contains("$[");
    let defines = expansion_assigned(word)
        .into_iter()
        .chain(matched)
        .map(|name| (Touch::Define, assigned(&name)));
    let element = text.split_once('[').filter(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
    });
    let element = element.and_then(|(_, rest)| rest.split_once(']'));
    let index = element
        .into_iter()
        .flat_map(|(index, _)| index_names(index));
    let index = index.map(|name| (Touch::Call, (Namespace::Var, name)));
    let values = arithmetic_expansion_texts(text)
        .into_iter()
        .flat_map(value_touches);
    defines
        .chain(values)
        .chain(index)
        .chain(parameter_reads(text, arithmetic))
        .collect()
}

pub(super) fn parameter_reads(text: &str, arithmetic: bool) -> Vec<(Touch, Key)> {
    let name_end = |rest: &str| {
        rest.find(|c: char| !(c == '_' || c.is_ascii_alphanumeric()))
            .unwrap_or(rest.len())
    };
    let mut names = Vec::new();
    for (at, _) in text.match_indices('$') {
        let rest = &text[at + 1..];
        if rest.starts_with('-') || rest.starts_with("{-") {
            names.push("options".to_string());
        }
        let rest = match rest.strip_prefix('{') {
            Some(inner) => {
                let (flags, inner) = match inner.strip_prefix('(') {
                    Some(flagged) => flagged.split_once(')').unwrap_or(("", flagged)),
                    None => ("", inner),
                };
                if flags.contains('P') {
                    names.push(ANY.to_string());
                }
                if flags.contains(['D', '%']) {
                    names.push(NAMED_DIRS.to_string());
                }
                inner
            }
            None => rest,
        };
        let marked = rest.trim_start_matches(['#', '+', '=', '~', '^', '!']);
        let asked = if rest[..rest.len() - marked.len()].contains('+') {
            ASKED
        } else {
            ""
        };
        let name = &marked[..name_end(marked)];
        if name.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic()) {
            let listed = TABLES.contains(&name) || name == COMPS;
            let entry = subscript(&marked[name.len()..]);
            let after = &marked[name.len() + entry.map_or(0, |entry| entry.len() + 2)..];
            let braced = text[at + 1..].starts_with('{');
            names.extend(after_colon(after).filter(|_| braced));
            names.extend(entry.filter(|_| !listed).into_iter().flat_map(index_names));
            let entry = entry.filter(|_| listed);
            names.push(entry.map_or_else(
                || name.to_string(),
                |entry| format!("{asked}{name}[{entry}]"),
            ));
        }
    }
    if arithmetic {
        names.extend(bare_names(text));
    }
    names.extend(named_directories(text));
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| (Touch::Call, (Namespace::Var, name)))
        .collect()
}

// the names arithmetic reads as parameters: the words that stand bare in it
fn bare_names(text: &str) -> Vec<String> {
    let name_end = |rest: &str| {
        rest.find(|c: char| !(c == '_' || c.is_ascii_alphanumeric()))
            .unwrap_or(rest.len())
    };
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c == '_' || c.is_ascii_alphabetic()) {
        let previous = rest[..start].chars().next_back();
        let expanded = rest[..start]
            .trim_end_matches(['{', '+', '#', '=', '~', '^', '!'])
            .ends_with('$');
        let tail = &rest[start..];
        let end = name_end(tail);
        if !expanded && !previous.is_some_and(|c| c.is_ascii_alphanumeric()) {
            names.push(tail[..end].to_string());
        }
        rest = &tail[end..];
    }
    names
}

// In braces, `${name:|other}` and its like name an array, and an offset or a length is
// arithmetic unless it begins with a letter, which zsh reads as a modifier.
fn after_colon(after: &str) -> impl Iterator<Item = String> {
    let rest = after.strip_prefix(':').unwrap_or_default();
    let mut depth = 0usize;
    let closes = |c: char| match c {
        '{' => {
            depth += 1;
            false
        }
        '}' if depth == 0 => true,
        '}' => {
            depth -= 1;
            false
        }
        _ => false,
    };
    let rest = &rest[..rest.find(closes).unwrap_or(rest.len())];
    let array = ["^^", "^", "|", "*"]
        .iter()
        .find_map(|mark| rest.strip_prefix(mark))
        .map(|array| name_of(array).to_string());
    let modified = |part: &&str| part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '&');
    let counted = match array.is_some() || rest.starts_with(['-', '+', '=', '?', '#', ':']) {
        true => "",
        false => rest,
    };
    let counted: Vec<String> = counted
        .split(':')
        .filter(|part| !modified(part))
        .flat_map(bare_names)
        .collect();
    array.into_iter().chain(counted)
}

// an array's subscript is arithmetic unless its flags make it a pattern or a key to look for
fn index_names(subscript: &str) -> Vec<String> {
    let flagged = subscript
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(')'));
    match flagged {
        Some((flags, _)) if flags.contains(['r', 'R', 'i', 'I', 'k', 'K']) => Vec::new(),
        Some((_, index)) => bare_names(index),
        None => bare_names(subscript),
    }
}

const NAMED_DIRS: &str = "nameddirs";

// `~name` at the start of a word, or after `:` or `=` in one, is a named directory or the
// directory a parameter holds; `=name` at the start of one is a command on the search path
pub(super) fn named_directories(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (at, _) in text.match_indices('~') {
        let before = text[..at].chars().next_back();
        let name = name_of(&text[at + 1..]);
        let begins = before.is_none_or(|c| c == ':' || c == '=');
        if begins && name.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic()) {
            names.extend([NAMED_DIRS.to_string(), name.to_string()]);
        }
    }
    let command = text.strip_prefix('=').map(name_of);
    if command.is_some_and(|name| !name.is_empty()) {
        names.push("path".to_string());
    }
    names
}

// marks a read that only asks whether a table has the entry
pub(super) const ASKED: &str = "+";

// the tables of the zsh/parameter module, whose entries are other things than variables
const TABLES: &[&str] = &[
    "aliases",
    "dis_aliases",
    "dis_functions",
    "dis_galiases",
    "dis_saliases",
    "functions",
    "galiases",
    "options",
    "parameters",
    "saliases",
    "widgets",
];

fn subscript(rest: &str) -> Option<&str> {
    let inner = rest.strip_prefix('[')?;
    let mut depth = 1usize;
    for (at, c) in inner.char_indices() {
        match c {
            '[' => depth += 1,
            ']' if depth == 1 => return Some(&inner[..at]),
            ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

// zsh reads a value in arithmetic as an expression, which may assign
pub(super) fn value_touches(arithmetic: &str) -> Vec<(Touch, Key)> {
    let mut out = Vec::new();
    let mut skip = 0;
    for (at, _) in arithmetic.match_indices('$') {
        if at < skip {
            continue;
        }
        let rest = &arithmetic[at + 1..];
        if rest.starts_with('{') {
            skip = at + 1 + braced_group_len(rest);
        }
        let name = match rest.chars().next() {
            Some('#' | '+' | '?' | '$' | '!' | '0'..='9') | None => continue,
            Some('(') if rest.starts_with("((") => continue,
            Some('(' | '`') => ANY,
            Some('{') => match rest[1..].chars().next() {
                Some('#' | '+') => continue,
                Some('(') => ANY,
                _ if is_index_lookup(&rest[1..]) => continue,
                _ => name_of(&rest[1..]),
            },
            Some(_) => name_of(rest),
        };
        if !name.is_empty() {
            out.push((Touch::Define, (Namespace::Var, format!("${name}"))));
        }
    }
    let named = parameter_reads(arithmetic, true)
        .into_iter()
        .map(|(_, (_, name))| name);
    out.extend(
        named
            .filter(|name| name != ANY)
            .map(|name| (Touch::Define, (Namespace::Var, format!("${name}")))),
    );
    out
}

fn braced_group_len(text: &str) -> usize {
    let mut depth = 0usize;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth <= 1 => return at + 1,
            '}' => depth -= 1,
            _ => {}
        }
    }
    text.len()
}

fn is_index_lookup(text: &str) -> bool {
    let after = &text[name_of(text).len()..];
    after
        .strip_prefix("[(")
        .and_then(|flags| flags.split_once(')'))
        .is_some_and(|(flags, _)| flags.contains(['i', 'I']))
}

fn name_of(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c == '_' || c.is_ascii_alphanumeric()))
        .unwrap_or(text.len());
    &text[..end]
}

fn arithmetic_expansion_texts(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (open, close) in [("$((", "))"), ("$[", "]")] {
        for (at, _) in text.match_indices(open) {
            let rest = &text[at + open.len()..];
            out.push(rest.find(close).map_or(rest, |end| &rest[..end]));
        }
    }
    out
}

// `repeat` and `[[ -eq ]]` evaluate their operands as arithmetic
fn arithmetic_operand_touches(word: &Word) -> Vec<(Touch, Key)> {
    let mut out = text_touches(word);
    out.extend(parameter_reads(word.text(), true));
    out.extend(value_touches(word.text()));
    let Some(Plain::Literal(text)) = word.plain() else {
        return out;
    };
    let names = expression_assigned(text);
    out.extend(names.iter().map(|name| (Touch::Define, assigned(name))));
    out
}

pub(super) fn expression_assigned(text: &str) -> Vec<String> {
    match script::parse(&format!("(( {text} ))")) {
        Ok(program) => walk::commands(&program.lists)
            .into_iter()
            .filter_map(|(_, command)| match command {
                Command::Arith(expr) => Some(expansion_assigned(expr)),
                _ => None,
            })
            .flatten()
            .collect(),
        Err(_) => vec![ANY.to_string()],
    }
}

fn match_references(text: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (at, _) in text.match_indices("(#") {
        let flags = text[at + 2..].split(')').next().unwrap_or_default();
        if flags.contains('b') {
            out.extend(["match", "mbegin", "mend"]);
        }
        if flags.contains('m') {
            out.extend(["MATCH", "MBEGIN", "MEND"]);
        }
    }
    out
}

pub(super) fn runs_code(text: &str) -> bool {
    let flagged = text.match_indices("${(").any(|(at, _)| {
        let flags = text[at + 3..].split(')').next().unwrap_or_default();
        flags.contains('e')
    });
    let qualified = trailing_glob_qualifiers(text).is_some_and(|(open, qualifiers)| {
        let code = qualifiers.char_indices().any(|(at, letter)| {
            letter == '+'
                || (letter == 'e'
                    && qualifiers[at + 1..]
                        .chars()
                        .next()
                        .is_some_and(|next| !next.is_ascii_alphanumeric()))
        });
        let pattern = text[..open]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || "*?]/._-~".contains(c));
        code && pattern
    });
    flagged || qualified
}

fn trailing_glob_qualifiers(text: &str) -> Option<(usize, &str)> {
    let text = text.trim_end();
    let mut quote = None;
    let mut escaped = false;
    let mut opened = Vec::new();
    let mut group = None;
    for (at, c) in text.char_indices() {
        group = None;
        match (quote, c) {
            _ if escaped => escaped = false,
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => escaped = true,
            (None, '\'' | '"') => quote = Some(c),
            (None, '(') => opened.push(at),
            (None, ')') => {
                let open = opened.pop()?;
                group = opened.is_empty().then_some((open, &text[open + 1..at]));
            }
            _ => {}
        }
    }
    group
}

pub(super) fn node_touches(command: &Command) -> Vec<(Touch, Key)> {
    match command {
        Command::For(node) => {
            let mut out: Vec<(Touch, Key)> = loop_assigned(node)
                .iter()
                .map(|name| (Touch::Define, assigned(name)))
                .collect();
            out.extend(for_touches(node));
            out
        }
        Command::Arith(expr) => {
            let mut out = text_touches(expr);
            out.extend(parameter_reads(expr.text(), true));
            out.extend(value_touches(expr.text()));
            out
        }
        Command::Repeat(node) => arithmetic_operand_touches(&node.count),
        Command::Case(node) => {
            let patterns = node.arms.iter().flat_map(|arm| &arm.patterns);
            std::iter::once(&node.word)
                .chain(patterns)
                .flat_map(text_touches)
                .collect()
        }
        Command::Cond(cond) => cond_touches(cond),
        Command::Redirected(_, redirects) => {
            let mut out = redirect_touches(redirects);
            let targets = redirects.iter().flat_map(|redirect| {
                let body = redirect.heredoc.as_ref().map(|heredoc| &heredoc.body);
                std::iter::once(&redirect.target).chain(body)
            });
            out.extend(targets.flat_map(text_touches));
            out
        }
        _ => Vec::new(),
    }
}

pub(super) fn for_touches(node: &For) -> Vec<(Touch, Key)> {
    match &node.list {
        ForList::Words(list) => list.iter().flat_map(text_touches).collect(),
        ForList::Arithmetic { init, cond, step } => [init, cond, step]
            .into_iter()
            .flat_map(|expr| {
                let mut out = parameter_reads(expr.text(), true);
                out.extend(value_touches(expr.text()));
                out
            })
            .collect(),
        ForList::Positional => Vec::new(),
    }
}

fn cond_touches(cond: &Cond) -> Vec<(Touch, Key)> {
    match cond {
        Cond::Not(inner) => cond_touches(inner),
        Cond::And(left, right) | Cond::Or(left, right) => {
            let mut out = cond_touches(left);
            out.extend(cond_touches(right));
            out
        }
        Cond::Unary(operator, operand) => {
            let mut out = text_touches(operand);
            let name = static_name(operand.text());
            match operator.text() {
                "-v" => out.push((Touch::Call, (Namespace::Var, name))),
                "-o" => out.push((Touch::Call, (Namespace::Var, format!("options[{name}]")))),
                _ => {}
            }
            out
        }
        Cond::Binary(left, operator, right)
            if ["-eq", "-ne", "-lt", "-le", "-gt", "-ge"].contains(&operator.text()) =>
        {
            let mut out = arithmetic_operand_touches(left);
            out.extend(arithmetic_operand_touches(right));
            out
        }
        Cond::Binary(left, _, right) => {
            let mut out = text_touches(left);
            out.extend(text_touches(right));
            out
        }
        Cond::Regex(left, right) => {
            let mut out = text_touches(left);
            out.extend(text_touches(right));
            let set = [
                "MATCH",
                "MBEGIN",
                "MEND",
                "match",
                "mbegin",
                "mend",
                "BASH_REMATCH",
            ];
            out.extend(set.iter().map(|name| (Touch::Define, assigned(name))));
            out.push((Touch::Call, (Namespace::Module, "zsh/regex".to_string())));
            out
        }
        Cond::Module(operator, operands) => {
            let module = match operator.text() {
                "-regex-match" => "zsh/regex",
                "-pcre-match" => "zsh/pcre",
                _ => ANY,
            };
            let module = (Touch::Call, (Namespace::Module, module.to_string()));
            let operands = operands.iter().flat_map(text_touches);
            operands.chain([module]).collect()
        }
    }
}
