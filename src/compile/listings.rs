//! Command substitutions that only print what the shell holds: `$(alias -L)`,
//! `$(bindkey '^I')`, `$(zle -la)`. zsh forks a copy of itself to run each. The
//! builtin changes nothing, so the bundle runs it in the shell that asked, with
//! its output in a file zsh makes and removes, and reads the file the way zsh
//! reads a substitution. Nothing about the shell's state is decided here: the
//! helper checks at startup that the words are the builtin they spell, and the
//! substitution as written is what runs when they are not or the file cannot
//! be made.

use crate::syntax::scan::Substitution;
use crate::syntax::walk;
use crate::syntax::{List, Simple, Value, Word};

pub(super) const HELPER: &str = include_str!("../../assets/listed.zsh");

const BARE: &str = "_.,:/@%+-";
const QUOTED: &str = "_.,:/@%+-*^=[]";
const STATUS: &[&str] = &["$?", "${?", "$status", "${status", "pipestatus"];
const FAILED: &str = "${_dot_zsh_listed_failed:+$( (( 0 )) )}";

// what stands before the command, between it and the substitution as written,
// and after that: inside double quotes, and as an assigned value outside them
struct Form(&'static str, &'static str, &'static str);

const QUOTED_FORM: Form = Form(
    "${${:-$((_dot_zsh_listed(",
    ")))}:+${_dot_zsh_listing-",
    "}}",
);
const ASSIGNED_FORM: Form = Form(
    "${${:-\"$((_dot_zsh_listed(",
    ")))\"}:+\"${_dot_zsh_listing-",
    "}\"}",
);

/// The expansion that stands for a substitution of `lists` whose command only
/// lists, as text for the place the substitution has in `text`.
pub(super) fn listed(
    lists: &[List],
    base: usize,
    text: &str,
    substitution: &Substitution,
) -> Option<String> {
    let original = &text[substitution.range.clone()];
    let command = text[substitution.inner.clone()].trim_matches(' ');
    if !original.starts_with("$(") || !lists_only(&words(command)?) {
        return None;
    }
    let start = base + substitution.range.start;
    let within = |word: &Word| {
        let substitutions = &word.expansions().substitutions;
        substitutions.iter().any(|found| found.range.start == start)
    };
    let simples = walk::simples(lists);
    let simple = simples
        .into_iter()
        .find(|simple| walk::parts(simple).into_iter().any(within))?;
    let site = Site::of(simple, within)?;
    let failed = if site.alone { FAILED } else { "" };
    let Form(open, middle, close) = match (substitution.quoted, substitution.in_param) {
        (true, _) => QUOTED_FORM,
        (false, false) if site.assigned => ASSIGNED_FORM,
        (false, _) => return None,
    };
    Some(format!("{open}{command}{middle}{original}{close}{failed}"))
}

/// A function body as zsh lists it, with each expansion made here replaced by
/// the substitution it stands for.
pub(crate) fn unlisted(body: &str) -> String {
    let mut body = body.to_string();
    for form in [QUOTED_FORM, ASSIGNED_FORM] {
        let mut search = 0;
        while let Some(found) = body[search..].find(form.0) {
            let start = search + found;
            let stood = stands_for(&body[start..], &form);
            search = start + form.0.len();
            if let Some((length, original)) = stood {
                body.replace_range(start..start + length, &original);
                search = start + original.len();
            }
        }
    }
    body
}

fn stands_for(text: &str, Form(open, middle, close): &Form) -> Option<(usize, String)> {
    let (command, rest) = text.strip_prefix(open)?.split_once(middle)?;
    let original = &rest[..=rest.find(')')?];
    let inner = original.strip_prefix("$(")?.strip_suffix(')')?;
    let rest = rest[original.len()..].strip_prefix(close)?;
    let rest = rest.strip_prefix(FAILED).unwrap_or(rest);
    (inner.trim_matches(' ') == command).then(|| (text.len() - rest.len(), original.to_string()))
}

struct Site {
    assigned: bool,
    alone: bool,
}

impl Site {
    /// Where in the command the substitution `within` finds stands, unless
    /// the command is one to leave as written.
    fn of(simple: &Simple, within: impl Fn(&Word) -> bool) -> Option<Self> {
        let words = walk::parts(simple);
        let substitutions: usize = words
            .iter()
            .map(|word| word.expansions().substitutions.len())
            .sum();
        let status = words
            .iter()
            .any(|word| STATUS.iter().any(|read| word.text().contains(read)));
        let alone = simple.words.is_empty();
        let plain = simple.redirects.is_empty() && !status && !(alone && substitutions > 1);
        let assigned = simple
            .assigns
            .iter()
            .any(|assign| matches!(&assign.value, Value::Scalar(value) if within(value)));
        plain.then_some(Self { assigned, alone })
    }
}

/// The words of a command spelled so that zsh reads the same words wherever it
/// reads the text: bare words and single-quoted ones of characters that mean
/// nothing to the shell, with one space between them.
fn words(command: &str) -> Option<Vec<&str>> {
    let balanced = command.chars().try_fold(0_usize, |open, c| match c {
        '[' => Some(open + 1),
        ']' => open.checked_sub(1),
        _ => Some(open),
    });
    if balanced != Some(0) {
        return None;
    }
    command.split(' ').map(word).collect()
}

fn word(text: &str) -> Option<&str> {
    let of = |text: &str, others: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || others.contains(c))
    };
    match text.strip_prefix('\'') {
        Some(rest) => rest.strip_suffix('\'').filter(|inner| of(inner, QUOTED)),
        None => Some(text).filter(|text| of(text, BARE)),
    }
}

/// Whether the command prints and does nothing else, by zsh's own account of
/// `alias`, `bindkey` and `zle`.
fn lists_only(words: &[&str]) -> bool {
    let words = match words {
        ["builtin", rest @ ..] => rest,
        _ => words,
    };
    match words {
        ["alias", args @ ..] => alias(args),
        ["bindkey", args @ ..] => bindkey(args),
        ["zle", args @ ..] => zle(args),
        _ => false,
    }
}

struct Args<'a> {
    flags: String,
    operands: &'a [&'a str],
}

// leading `-x` clusters of `allowed` letters, `--` ending them; the letter
// `valued` alone takes the next word as its value. A word zsh may read as a
// `+x` cluster, or a `-` alone, is not read here.
fn args<'a>(args: &'a [&'a str], allowed: &str, valued: &str) -> Option<Args<'a>> {
    if args.iter().any(|arg| arg.starts_with('+') || *arg == "-") {
        return None;
    }
    let mut flags = String::new();
    let mut rest = args;
    while let [first, after @ ..] = rest {
        let Some(cluster) = first.strip_prefix('-') else {
            break;
        };
        rest = after;
        if cluster == "-" {
            break;
        }
        if cluster == valued {
            let [_, after @ ..] = rest else {
                return None;
            };
            rest = after;
        } else if !cluster.chars().all(|c| allowed.contains(c)) {
            return None;
        }
        flags.push_str(cluster);
    }
    Some(Args {
        flags,
        operands: rest,
    })
}

// alias [-gmrsL] [name ...]: a name with `=` defines; with -m every name is a pattern
fn alias(words: &[&str]) -> bool {
    args(words, "gmrsL", "").is_some_and(|args| {
        args.flags.contains('m') || !args.operands.iter().any(|name| name.contains('='))
    })
}

// bindkey [-M keymap | -a] [-L] [key], bindkey -l [-L] [keymap ...], bindkey -p prefix:
// -e and -v link the main keymap, and a second operand binds
fn bindkey(words: &[&str]) -> bool {
    args(words, "alLp", "M").is_some_and(|args| {
        let has = |flag| args.flags.contains(flag);
        match args.operands.len() {
            _ if has('l') => !has('p') && !has('a') && !has('M'),
            _ if has('a') && has('M') => false,
            0 => !has('p'),
            1 => true,
            _ => false,
        }
    })
}

// zle -l [-L | -a] [widget ...]
fn zle(words: &[&str]) -> bool {
    let [first, operands @ ..] = words else {
        return false;
    };
    let lists = first
        .strip_prefix("-l")
        .is_some_and(|rest| rest.chars().all(|c| "La".contains(c)));
    lists
        && !operands
            .iter()
            .any(|operand| operand.starts_with(['-', '+']))
}

#[cfg(test)]
#[path = "../../tests/unit/compile/listings_tests.rs"]
mod tests;
