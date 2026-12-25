//! `cached_eval` output that is a standard autoloadable `#compdef` script,
//! written as a file on `fpath` instead of into the bundle: compinit binds it
//! from its `#compdef` line and loads it on the first Tab.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::syntax::{Command, List, Logic};

use crate::syntax::known::Known;
use crate::syntax::quote;
use crate::syntax::script::Script;
use crate::syntax::walk;

#[derive(Debug, Default, Clone)]
pub(crate) struct Completions {
    dir: Option<PathBuf>,
    placed: bool,
    files: BTreeMap<String, String>,
}

impl Completions {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            ..Self::default()
        }
    }

    pub(crate) fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    pub(crate) fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }

    pub(crate) fn fpath(&self) -> Option<String> {
        let dir = self.dir.as_ref()?.to_str()?;
        Some(format!("fpath=({} \"${{fpath[@]}}\")\n", quote::word(dir)))
    }

    pub(crate) fn place(&mut self) -> String {
        let text = self.fpath().unwrap_or_default();
        self.placed |= !text.is_empty();
        text
    }

    // the commands and the functions compinit sets from the script's file
    pub(crate) fn binds(&self, script: &Script) -> Option<(Vec<String>, Vec<String>)> {
        if !self.placed {
            return None;
        }
        autoloadable(script)?;
        let commands = script.text.lines().next()?.strip_prefix("#compdef ")?;
        let functions = script.program.lists.iter().filter_map(defined).flatten();
        Some((
            commands.split_whitespace().map(str::to_string).collect(),
            functions.collect(),
        ))
    }

    pub(crate) fn take(&mut self, script: &Script) -> Option<(PathBuf, Vec<(String, usize)>)> {
        if !self.placed {
            return None;
        }
        let name = autoloadable(script)?;
        let file = self.dir.as_ref()?.join(&name);
        let functions = script
            .program
            .lists
            .iter()
            .flat_map(|list| {
                let line = list.line;
                defined(list)
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |name| (name, line))
            })
            .collect();
        self.files.insert(name, script.text.clone());
        Some((file, functions))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

fn autoloadable(script: &Script) -> Option<String> {
    let names: Vec<String> = script
        .text
        .lines()
        .next()?
        .strip_prefix("#compdef ")?
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let plain = |name: &String| !name.starts_with('-') && name.bytes().all(quote::is_plain);
    if names.is_empty() || !names.iter().all(plain) {
        return None;
    }
    let (last, rest) = script.program.lists.split_last()?;
    let (function, mut binds_names) = dispatch(last, &names)?;
    let file_name = function.starts_with('_')
        && !function.contains('/')
        && function.bytes().all(quote::is_plain);
    if !file_name {
        return None;
    }
    let mut defines = false;
    for list in rest {
        if let Some(defined) = defined(list) {
            defines |= defined.contains(&function);
            continue;
        }
        let words = walk::sole_simple(list)
            .filter(|simple| simple.assigns.is_empty() && simple.redirects.is_empty())
            .map(walk::words)?;
        match words.first().and_then(|word| Known::parse(word)) {
            Some(Known::Autoload) => {}
            Some(Known::Compdef) if binds(&words, &function, &names) => binds_names = true,
            _ => return None,
        }
    }
    (defines && binds_names).then_some(function)
}

fn defined(list: &List) -> Option<Vec<String>> {
    if list.background || list.sublist.negated || list.sublist.pipe.next.is_some() {
        return None;
    }
    let definition = match (&list.sublist.pipe.command, &list.sublist.next) {
        (Command::Function(node), None) => node,
        (Command::Arith(_), Some((Logic::Or, next)))
            if next.next.is_none() && next.pipe.next.is_none() && !next.negated =>
        {
            match &next.pipe.command {
                Command::Function(node) => node,
                _ => return None,
            }
        }
        _ => return None,
    };
    (!definition.is_anonymous()).then(|| {
        definition
            .names
            .iter()
            .map(|name| name.text().to_string())
            .collect()
    })
}

fn binds(words: &[String], function: &str, names: &[String]) -> bool {
    words.len() > 2 && words[1] == function && words[2..] == *names
}

// the function the script calls when it is read as that function's file, and whether it binds
// the names when it is sourced: a script that binds none leaves them unbound in the sources
fn dispatch(list: &List, names: &[String]) -> Option<(String, bool)> {
    let Command::If(node) = walk::sole(list)? else {
        return None;
    };
    let words = |lists: &[List]| match lists {
        [list] => walk::sole_simple(list)
            .filter(|simple| simple.assigns.is_empty() && simple.redirects.is_empty())
            .map(walk::words),
        _ => None,
    };
    let test = words(&node.cond.lists)?;
    let [open, stack, equals, quoted, close] = test.as_slice() else {
        return None;
    };
    let function = quoted.strip_prefix('"')?.strip_suffix('"')?.to_string();
    let test = open == "[" && stack == "\"$funcstack[1]\"" && equals == "=" && close == "]";
    let calls = words(&node.then.lists)?.first() == Some(&function);
    let otherwise = match &node.else_ {
        None => Some(false),
        Some(body) => words(&body.lists)
            .filter(|words| {
                Known::parse(&words[0]) == Some(Known::Compdef) && binds(words, &function, names)
            })
            .map(|_| true),
    };
    let bound = otherwise.filter(|_| test && calls && node.elif.is_empty())?;
    Some((function, bound))
}

#[cfg(test)]
#[path = "../../tests/unit/compile/completions_tests.rs"]
mod tests;
