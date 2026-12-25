//! Reads of zsh's command table, `$commands[name]`, in the first command a
//! statement runs. zsh expands that command's words before anything in the
//! statement takes effect, so the search path in front of the statement is the
//! one the read sees, and the build answers it under the rule for a command
//! test. A command behind tests the build decides is the first as well: such
//! a test changes nothing. Only the lookup is answered: what the expansion
//! does with the path stays in the text.
//!
//! A lookup the build answers leaves zsh's table of commands unfilled where
//! the sources fill it. Code that shows the difference, `unhash`, `hash`, or
//! `hash_list_all` turned off, has every lookup of its target left to zsh.

use std::ops::Range;

use crate::syntax::{Command, List};

use super::truth::Decide;
use super::{Compiler, Cx};
use crate::eval::options::Opt;
use crate::syntax::quote;
use crate::syntax::scan;
use crate::syntax::script::Script;

const TABLE: &str = "commands[";

impl Compiler {
    /// The text that answers each lookup `list` makes first, by byte range in the script.
    pub(super) fn lookups(
        &self,
        script: &Script,
        list: Option<&List>,
        cx: &Cx,
    ) -> Vec<(Range<usize>, String)> {
        let known = self.progress.state.options.get(Opt::KshArrays) == Some(false);
        let reads = |list: &&List| script.text[list.span.clone()].contains(TABLE);
        let answered = known && !cx.analysis && !self.sticky.table_shown;
        let Some(list) = list.filter(reads).filter(|_| answered) else {
            return Vec::new();
        };
        let mut answers = Vec::new();
        let mut node = Some(&list.sublist);
        while let Some(sublist) = node {
            answers.extend(self.answers(&script.text, &sublist.pipe.command));
            let decided = self.pipe_truth(sublist, Decide::Commands).is_some();
            node = sublist
                .next
                .as_ref()
                .filter(|_| decided)
                .map(|(_, next)| &**next);
        }
        answers
    }

    /// Notes that compiled code shows what zsh's table of commands holds; the
    /// target is compiled again with its lookups left to zsh.
    pub(super) fn table_shown(&mut self) {
        if !self.dead && !self.sticky.table_shown {
            self.sticky.table_shown = true;
            self.sticky.recompile = true;
        }
    }

    /// The same for `hash` and `unhash` of commands, by their arguments.
    pub(super) fn table_command(&mut self, name: &str, args: &[crate::syntax::Word]) {
        let other = |arg: &crate::syntax::Word| {
            let text = arg.text();
            text.starts_with('-') && text.contains(['d', 'f', 'a', 's'])
        };
        if matches!(name, "hash" | "unhash") && !args.iter().any(other) {
            self.table_shown();
        }
    }

    fn answers(&self, text: &str, command: &Command) -> Vec<(Range<usize>, String)> {
        if !expands_first(command) {
            return Vec::new();
        }
        let scan = scan::within(std::slice::from_ref(&List::of(command.clone())), 0);
        let reads = scan.command_refs.iter().filter(|_| !scan.assigns);
        reads.filter_map(|range| self.answer(text, range)).collect()
    }

    fn answer(&self, text: &str, range: &Range<usize>) -> Option<(Range<usize>, String)> {
        let read = Read::parse(&text[range.clone()], &text[range.end..])?;
        let state = &self.progress.state;
        let unset_reads = state.options.get(Opt::Unset) == Some(true);
        let value = match (&read.form, state.lists(read.name)?) {
            (Form::Count, listed) => u8::from(listed).to_string(),
            (_, true) => state
                .listed_ahead(read.name)
                .filter(|path| quote::is_plain_path(path))?,
            (Form::Tested, false) => String::new(),
            (Form::Whole | Form::Modified, false) => unset_reads.then(String::new)?,
        };
        let replaced = match read.form {
            Form::Count | Form::Whole => range.clone(),
            Form::Tested | Form::Modified => {
                let start = range.start + "${".len();
                start..start + TABLE.len() + read.name.len() + "]".len()
            }
        };
        Some((replaced, quote::held(&value)))
    }
}

// a command whose words are all expanded before any of them takes effect
fn expands_first(command: &Command) -> bool {
    match command {
        Command::Cond(_) | Command::Arith(_) => true,
        Command::Simple(simple) => !simple.assigns.iter().any(|assign| {
            let name = assign.name.text().split('[').next();
            matches!(name, Some("path" | "PATH" | "commands"))
        }),
        _ => false,
    }
}

struct Read<'a> {
    name: &'a str,
    form: Form,
}

enum Form {
    // `$+commands[name]`: whether the table lists the name
    Count,
    // the whole expansion is the entry
    Whole,
    // `${commands[name]:-word}` and `:+`, which treat no entry like an empty one
    Tested,
    // `${commands[name]:A}` and the like, which give the same for no entry as for an empty one
    Modified,
}

impl<'a> Read<'a> {
    // `expansion` runs from its `$` to its end, `after` is the text behind it
    fn parse(expansion: &'a str, after: &str) -> Option<Self> {
        let braced = expansion
            .strip_prefix("${")
            .and_then(|rest| rest.strip_suffix('}'));
        let inner = braced.or_else(|| expansion.strip_prefix('$'))?;
        if braced.is_none() && after.starts_with([':', '[']) {
            return None;
        }
        let (count, inner) = match inner.strip_prefix('+') {
            Some(rest) => (true, rest),
            None => (false, inner),
        };
        let (name, rest) = inner.strip_prefix(TABLE)?.split_once(']')?;
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_.+-".contains(&byte);
        if name.is_empty() || !name.bytes().all(plain) {
            return None;
        }
        let form = match rest {
            "" if count => Form::Count,
            "" => Form::Whole,
            _ if count || braced.is_none() => return None,
            _ if rest.starts_with(":-") || rest.starts_with(":+") => Form::Tested,
            _ if modifiers(rest) => Form::Modified,
            _ => return None,
        };
        Some(Self { name, form })
    }
}

// one or more of the modifiers that take no argument
fn modifiers(rest: &str) -> bool {
    let pairs = rest.as_bytes().chunks(2);
    !rest.is_empty()
        && pairs
            .into_iter()
            .all(|pair| matches!(pair, [b':', letter] if b"AaPhtrelu".contains(letter)))
}

#[cfg(test)]
#[path = "../../tests/unit/compile/lookups_tests.rs"]
mod tests;
