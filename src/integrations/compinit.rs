//! `compinit` without its audit and dump check while the stamp beside the dump
//! says nothing it scans has changed. A `compinit` call whose options the
//! build reads is guarded wherever it stands; in oh-my-zsh's section, in the
//! versions known here, the two metadata reads of the dump go the same way.
//!
//! What the audit leaves in the shell is not known here. Where the call runs
//! as written, a copy of the shell made in front of it runs the call and its
//! `-C` form once more, and the stamp records what the first left that the
//! second did not, once giving the second the same has been seen to work.

use std::ops::{Range, RangeInclusive};

use crate::syntax::{self, Command, List, Program};

use crate::syntax::known::Known;
use crate::syntax::quote;
use crate::syntax::script::{Script, Segment};
use crate::syntax::walk;

pub(crate) const HELPERS: &str = include_str!("../../assets/compinit.zsh");

const CURRENT: &str = "_dot_zsh_dump_current";

const STAMP: &str = "_dot_zsh_dump_stamp";

const AUDITED: &str = "_dot_zsh_audited";

const GO: &str = "_dot_zsh_dump_go";

const LINK: &str = "_dot_zsh_dump_link";

const FOLLOWS: &str = "_dot_zsh_dump_follows";

const STATE: &str = "_dot_zsh_dump_state";

const SETTLE: &str = "_dot_zsh_dump_settle";

const FULL: &str = "_dot_zsh_dump_full";

const CODE: &str = "_dot_zsh_dump_code";

const METADATA: &str = "_omz_compdump_has_metadata";

// the lines oh-my-zsh looks for in the dump; the stamp is written only for a dump that holds them
const READ: &str = "\"$zcompdump_revision\"$'\\n'\"$zcompdump_fpath\"";

// from the metadata function to its `unset -f`, before and since ohmyzsh/ohmyzsh#14328
const SECTIONS: [u64; 2] = [0x2fbd_9997_223f_7e8a, 0x00e9_1225_5fa1_f6e6];

pub(crate) enum Found {
    Section(Box<Section>),
    Unrecognized(u64),
}

pub(crate) struct Section {
    pub segments: Range<usize>,
    pub lists: Range<usize>,
    pub lines: RangeInclusive<usize>,
    parts: Parts,
}

// the section's own text, cut where the guard goes in
struct Parts {
    test: String,
    secure: String,
    all: String,
    flag: String,
    fast: String,
    rest: String,
    tail: String,
}

impl Section {
    /// The section behind its guard. `table` is whether the target's code
    /// shows zsh's table of commands, which the audit may fill.
    pub(crate) fn text(&self, table: bool) -> String {
        let Parts {
            test,
            secure,
            all,
            flag,
            fast,
            rest,
            tail,
        } = &self.parts;
        let shown = shown(table);
        let runs = format!("if {test}; then {}; else {}; fi", both(secure), both(all));
        format!(
            "if if {test}; then\n\
             {CURRENT} {READ} {shown}{secure}\n\
             else\n\
             {CURRENT} {READ} {shown}{all}\n\
             fi; then\n\
             {flag}{}{fast}{}{tail}{}\
             else\n\
             {{\n\
             {flag}{}{rest}{}\
             {STAMP}\n\
             }} {}\n\
             {tail}{}\
             fi\n",
            ended(flag),
            ended(fast),
            ended(tail),
            ended(flag),
            ended(rest),
            witness(&runs),
            ended(tail),
        )
    }
}

// `1` where the table of commands is to be left as the call as written leaves it
fn shown(table: bool) -> &'static str {
    if table { "1" } else { "''" }
}

struct Call {
    span: Range<usize>,
    args: String,
}

pub(crate) fn find(script: &Script, lists: &[List], segments: &[Option<Segment>]) -> Option<Found> {
    let first = segments.iter().position(|segment| {
        segment
            .as_ref()
            .and_then(|segment| walk::sole_simple(&lists[segment.lists.start]))
            .is_some_and(|simple| {
                simple.words.is_empty()
                    && simple
                        .assigns
                        .first()
                        .is_some_and(|assign| assign.name.text() == "zcompdump_refresh")
            })
    })?;
    let last = first
        + segments[first..].iter().position(|segment| {
            segment
                .as_ref()
                .and_then(|segment| walk::sole_simple(&lists[segment.lists.end - 1]))
                .is_some_and(|simple| walk::words(simple) == ["unset", "-f", METADATA])
        })?;
    let owned: Vec<&Segment> = segments[first.checked_sub(1)?..=last]
        .iter()
        .map(Option::as_ref)
        .collect::<Option<_>>()?;
    let (definition, owned) = owned.split_first()?;
    let end = owned.last()?;
    let fingerprint = syntax::fingerprint(&lists[definition.lists.start..end.lists.end]);
    let parts = SECTIONS
        .contains(&fingerprint)
        .then(|| section(script, lists, owned))
        .flatten();
    Some(match parts {
        None => Found::Unrecognized(fingerprint),
        Some(parts) => Found::Section(Box::new(Section {
            segments: first..last + 1,
            lists: owned[0].lists.start..end.lists.end,
            lines: *owned[0].lines.start()..=*end.lines.end(),
            parts,
        })),
    })
}

// the statements are: the refresh flag, the check, compinit, the append, and two that unset
fn section(script: &Script, lists: &[List], owned: &[&Segment]) -> Option<Parts> {
    let [flag, check, init, append, unset, undefine] = owned else {
        return None;
    };
    let [list] = &lists[init.lists.clone()] else {
        return None;
    };
    let Some(Command::If(node)) = walk::sole(list) else {
        return None;
    };
    let (Some(other), true) = (&node.else_, node.elif.is_empty()) else {
        return None;
    };
    let (secure, all) = (call(&node.then)?, call(other)?);
    let test = script.text.get(span(&node.cond)?)?;
    let test = test.trim_end_matches([';', ' ', '\t', '\n']);
    let start = script.byte_range(&init.lines).start;
    let mut fast = script.lines(&init.lines).to_string();
    for call in [&all, &secure] {
        let line = script.text[..call.span.start]
            .rfind('\n')
            .map_or(0, |at| at + 1);
        let indent = script.text.get(line..call.span.start)?;
        let range = call.span.start.checked_sub(start)?..call.span.end.checked_sub(start)?;
        fast.replace_range(range, &loaded(&call.args, indent));
    }
    let rest = script.lines(&(*check.lines.start()..=*append.lines.end()));
    let tail = script.lines(&(*unset.lines.start()..=*undefine.lines.end()));
    Some(Parts {
        test: test.to_string(),
        secure: secure.args,
        all: all.args,
        flag: script.lines(&flag.lines).to_string(),
        fast,
        rest: rest.to_string(),
        tail: tail.to_string(),
    })
}

fn ended(text: &str) -> &'static str {
    if text.ends_with('\n') { "" } else { "\n" }
}

fn span(program: &Program) -> Option<Range<usize>> {
    Some(program.lists.first()?.span.start..program.lists.last()?.span.end)
}

fn call(arm: &Program) -> Option<Call> {
    let named = |words: &[String]| words.first().and_then(|word| Known::parse(word));
    let mut calls = arm.lists.iter().filter_map(|list| {
        let words = walk::words(walk::sole_simple(list)?);
        (named(&words) == Some(Known::Compinit)).then(|| (list.span.clone(), words))
    });
    let (span, words) = calls.next().filter(|_| calls.next().is_none())?;
    let nested = walk::commands(&arm.lists)
        .into_iter()
        .filter(|(_, command)| match command {
            Command::Simple(simple) => named(&walk::words(simple)) == Some(Known::Compinit),
            _ => false,
        })
        .count();
    let args = read(&words).filter(|_| nested == 1)?;
    Some(Call { span, args })
}

/// A `compinit` call behind its guard. `table` is whether the target's code
/// shows zsh's table of commands, which the audit may fill.
pub(crate) fn guarded(words: &[String], table: bool) -> Option<String> {
    let args = read(words)?;
    Some(format!(
        "if {CURRENT} '' {}{args}; then\n\
         {}\n\
         else\n\
         {{\n\
         compinit{args}\n\
         {STAMP}\n\
         }} {}\n\
         fi\n",
        shown(table),
        loaded(&args, ""),
        witness(&both(&args)),
    ))
}

// a copy of the shell made where the call as written starts. Told that the call returned, it
// runs `runs` and stamps what the call left that its loaded form did not; the shell waits for
// it unless a prompt follows
fn witness(runs: &str) -> String {
    format!(
        "9> >(exec >/dev/null 2>&1; {GO} && {{ {{ {LINK} && {{ {runs}; {SETTLE} }} }} & \
         {FOLLOWS} || wait }})"
    )
}

// the call as written, whose state is kept, and then its loaded form
fn both(args: &str) -> String {
    format!(
        "{FULL}=$(compinit{args} </dev/null >/dev/null; {STATE} $?); \
         compinit -C{args} </dev/null"
    )
}

// the guard may name wordcode of the dump to load in its place
fn loaded(args: &str, indent: &str) -> String {
    format!("compinit -C{args} \"${{{CODE}[@]}}\"\n{indent}{AUDITED}")
}

// `-i`, `-u` and `-d FILE` keep the dump and choose the audit; a call with anything else stays as written
fn read(words: &[String]) -> Option<String> {
    let (name, args) = words.split_first()?;
    if name != "compinit" {
        return None;
    }
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let read = match arg.as_str() {
            "-i" | "-u" => true,
            "-d" => rest.next().is_none_or(|dump| names_a_file(dump)),
            _ => false,
        };
        if !read {
            return None;
        }
    }
    Some(args.iter().map(|arg| format!(" {arg}")).collect())
}

/// The dump a `compinit` call names: its own default, or one of its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dumped {
    Default,
    Word(usize),
}

/// Which argument names the dump, as `compinit` reads its options: the word
/// after `-d` unless that is an option too. `None` where an option is not
/// known.
pub(crate) fn dumped(args: &[Option<String>]) -> Option<Dumped> {
    let mut dump = Dumped::Default;
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        at += 1;
        match arg.as_deref()? {
            "-d" => {
                let option = |next: &Option<String>| {
                    matches!(next.as_deref(), Some("-d" | "-f" | "-Q" | "-C"))
                };
                if args.get(at).is_some_and(|next| !option(next)) {
                    dump = Dumped::Word(at);
                    at += 1;
                }
            }
            "-D" | "-i" | "-u" | "-C" | "-w" => {}
            _ => break,
        }
    }
    Some(dump)
}

fn names_a_file(word: &str) -> bool {
    let inner = word
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(word);
    let plain = |byte: u8| quote::is_plain(byte) || matches!(byte, b'~' | b'$' | b'{' | b'}');
    !inner.is_empty() && !inner.starts_with('-') && inner.bytes().all(plain)
}

#[cfg(test)]
#[path = "../../tests/unit/integrations/compinit_tests.rs"]
mod tests;
