//! Aliases zsh expands as it parses the sources, for the build to expand in
//! the bundle: wordcode from `zcompile -U` expands none, and a bundle read as
//! text could expand a word again, so such words are quoted.

mod plan;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) use plan::{Left, apply, mentioned, mentioned_anywhere, plan};

use super::shared::Shared;

type Entries = Shared<BTreeMap<String, Entry>>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Known {
        text: String,
        global: bool,
    },
    // `returning`: a text the alias may have could run `return`
    // `words`: the words of the texts it may have, `None` when one of them is not known
    Unknown {
        global: Option<bool>,
        returning: bool,
        words: Option<BTreeSet<String>>,
    },
}

impl Entry {
    fn global(&self) -> Option<bool> {
        match self {
            Entry::Known { global, .. } => Some(*global),
            Entry::Unknown { global, .. } => *global,
        }
    }

    fn returning(&self) -> bool {
        match self {
            Entry::Known { text, .. } => returns(text),
            Entry::Unknown { returning, .. } => *returning,
        }
    }

    fn words(&self) -> Option<BTreeSet<String>> {
        match self {
            Entry::Known { text, .. } => Some(words(text).map(str::to_string).collect()),
            Entry::Unknown { words, .. } => words.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Table {
    names: Entries,
    suffixes: Entries,
    any: bool,
    pub option: Option<bool>,
}

impl Default for Table {
    fn default() -> Self {
        Self {
            names: Entries::default(),
            suffixes: Entries::default(),
            any: false,
            option: Some(true),
        }
    }
}

const COMMAND_ENDS: [char; 7] = [';', '&', '|', '(', ')', '{', '\n'];

/// Whether the character may stand in the name of an alias as the build reads one out of text.
pub(crate) fn in_name(c: char) -> bool {
    c.is_alphanumeric() || "_-.+:@%,".contains(c)
}

/// The words of a text that may each name an alias.
pub(crate) fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !in_name(c))
        .filter(|word| !word.is_empty())
}

// how many aliases deep the text of one is read for the aliases it uses in turn
const NESTED: usize = 8;

// whether the text of an alias may run `return` where zsh expands it
fn returns(text: &str) -> bool {
    text.split(COMMAND_ENDS).any(|command| {
        let mut words = command.split_whitespace().peekable();
        let computed = words
            .peek()
            .is_some_and(|first| first.starts_with(['$', '`', '"', '\'', '\\']));
        computed || words.any(|word| matches!(word, "return" | "eval"))
    })
}

/// The definitions last written out and what they were written from. A table
/// is written out for every statement zsh is asked about, and few statements
/// change it.
struct Written {
    names: Entries,
    suffixes: Entries,
    marker: String,
    text: String,
}

thread_local! {
    static WRITTEN: RefCell<Option<Written>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Regular,
    Global,
    Suffix,
}

impl Table {
    pub(crate) fn define(&mut self, kind: Kind, name: &str, text: Option<String>) {
        let global = kind == Kind::Global;
        let entry = text.map_or(
            Entry::Unknown {
                global: Some(global),
                returning: true,
                words: None,
            },
            |text| Entry::Known { text, global },
        );
        put(self.entries(kind == Kind::Suffix), name, entry);
    }

    fn entries(&mut self, suffix: bool) -> &mut Entries {
        if suffix {
            &mut self.suffixes
        } else {
            &mut self.names
        }
    }

    pub(crate) fn remove(&mut self, suffix: bool, name: &str) {
        let table = self.entries(suffix);
        if table.contains_key(name) {
            table.remove(name);
        }
    }

    pub(crate) fn remove_where(&mut self, suffix: bool, matches: impl Fn(&str) -> bool) {
        let table = self.entries(suffix);
        if table.keys().any(|name| matches(name)) {
            table.retain(|name, _| !matches(name));
        }
    }

    pub(crate) fn maybe_remove(&mut self, suffix: bool, name: &str) {
        let table = self.entries(suffix);
        let known = table
            .get(name)
            .map(|entry| (entry.global(), entry.returning(), entry.words()));
        if let Some((global, returning, words)) = known {
            let unknown = Entry::Unknown {
                global,
                returning,
                words,
            };
            put(table, name, unknown);
        }
    }

    pub(crate) fn forget(&mut self, name: &str) {
        let unknown = Entry::Unknown {
            global: None,
            returning: true,
            words: None,
        };
        put(&mut self.names, name, unknown.clone());
        put(&mut self.suffixes, name, unknown);
    }

    pub(crate) fn names(&self, name: &str) -> bool {
        self.names.contains_key(name) || self.suffixes.contains_key(name)
    }

    /// Whether the word names an alias the build saw set that may run
    /// `return` where zsh expands it: its text names `return` or `eval`,
    /// computes a command word, uses such an alias in turn, or is not known.
    /// Aliases set by code the build cannot read are not counted.
    pub(crate) fn may_return(&self, word: &str) -> bool {
        self.returns_within(word, NESTED)
    }

    fn returns_within(&self, word: &str, depth: usize) -> bool {
        let suffix = word
            .rsplit_once('.')
            .and_then(|(_, suffix)| self.suffixes.get(suffix));
        let mut entries = self.names.get(word).into_iter().chain(suffix);
        entries.any(|entry| match entry {
            Entry::Known { text, .. } => {
                depth == 0
                    || entry.returning()
                    || text
                        .split(COMMAND_ENDS)
                        .flat_map(str::split_whitespace)
                        .any(|word| self.returns_within(word, depth - 1))
            }
            Entry::Unknown { returning, .. } => *returning,
        })
    }

    /// The aliases zsh expands in turn where it reads `word` as one: those its text names, and
    /// theirs. `None` when the text of one of them is not known.
    pub(crate) fn named_in_turn(&self, word: &str) -> Option<Vec<String>> {
        let mut found = BTreeSet::new();
        let mut pending = vec![word.to_string()];
        while let Some(word) = pending.pop() {
            let suffix = word
                .rsplit_once('.')
                .and_then(|(_, suffix)| self.suffixes.get(suffix));
            for entry in self.names.get(&word).into_iter().chain(suffix) {
                let named = entry.words()?;
                for next in named.into_iter().filter(|next| self.reads_as_alias(next)) {
                    if found.insert(next.clone()) {
                        pending.push(next);
                    }
                }
            }
        }
        Some(found.into_iter().collect())
    }

    fn reads_as_alias(&self, word: &str) -> bool {
        let suffix = word.rsplit_once('.').map(|(_, suffix)| suffix);
        self.names.contains_key(word)
            || suffix.is_some_and(|suffix| self.suffixes.contains_key(suffix))
    }

    /// The names zsh may expand wherever a word stands: the global aliases, and those of a kind
    /// the build does not know.
    pub(crate) fn anywhere(&self) -> impl Iterator<Item = &str> {
        let global = |(_, entry): &(&String, &Entry)| entry.global() != Some(false);
        self.names
            .iter()
            .filter(global)
            .map(|(name, _)| name.as_str())
    }

    pub(crate) fn expands_at(&self, name: &str, command: bool) -> bool {
        self.names
            .get(name)
            .is_some_and(|entry| command || entry.global() != Some(false))
    }

    pub(crate) fn forget_all(&mut self) {
        self.any = true;
    }

    pub(crate) fn merge(&mut self, other: &Table) {
        merge_entries(&mut self.names, &other.names);
        merge_entries(&mut self.suffixes, &other.suffixes);
        self.any |= other.any;
        if self.option != other.option {
            self.option = None;
        }
    }

    pub(crate) fn apply(&mut self, before: &Table, after: &Table) {
        apply_entries(&mut self.names, &before.names, &after.names);
        apply_entries(&mut self.suffixes, &before.suffixes, &after.suffixes);
        self.any |= after.any && !before.any;
        if before.option != after.option {
            self.option = after.option;
        }
    }

    fn definitions(&self, marker: &str) -> String {
        let of_these = |written: &&Written| {
            written.names.same(&self.names)
                && written.suffixes.same(&self.suffixes)
                && written.marker == marker
        };
        let written = WRITTEN.with_borrow(|written| {
            let written = written.as_ref().filter(of_these);
            written.map(|written| written.text.clone())
        });
        written.unwrap_or_else(|| {
            let text = self.written(marker);
            WRITTEN.set(Some(Written {
                names: self.names.clone(),
                suffixes: self.suffixes.clone(),
                marker: marker.to_string(),
                text: text.clone(),
            }));
            text
        })
    }

    fn written(&self, marker: &str) -> String {
        let mut out = String::new();
        for (name, entry) in &self.names {
            let line = match entry {
                Entry::Known { text, global } => {
                    let flag = if *global { "-g " } else { "" };
                    format!(
                        "alias {flag}-- {}\n",
                        crate::syntax::quote::word(&format!("{name}={text}"))
                    )
                }
                Entry::Unknown { global, .. } => {
                    let flag = if *global == Some(false) { "" } else { "-g " };
                    format!(
                        "alias {flag}-- {}\n",
                        crate::syntax::quote::word(&format!("{name}={marker}"))
                    )
                }
            };
            out.push_str(&line);
        }
        for (name, entry) in &self.suffixes {
            let text = match entry {
                Entry::Known { text, .. } => text.clone(),
                Entry::Unknown { .. } => marker.to_string(),
            };
            out.push_str(&format!(
                "alias -s -- {}\n",
                crate::syntax::quote::word(&format!("{name}={text}"))
            ));
        }
        out
    }

    pub(crate) fn parse_definitions(&self, marker: &str) -> String {
        let mut out = self.definitions(marker);
        if self.option == Some(false) {
            out.push_str("setopt no_aliases\n");
        }
        out
    }
}

fn put(entries: &mut Entries, name: &str, entry: Entry) {
    if entries.get(name) != Some(&entry) {
        entries.insert(name.to_string(), entry);
    }
}

fn merge_entries(left: &mut Entries, right: &Entries) {
    if left.same(right) {
        return;
    }
    let differing = |(name, one): (&String, &Entry)| {
        let other = right.get(name);
        (other != Some(one)).then(|| (name.clone(), merged(Some(one), other)))
    };
    let only_right = |(name, other): (&String, &Entry)| {
        (!left.contains_key(name)).then(|| (name.clone(), merged(None, Some(other))))
    };
    let unknown: Vec<(String, Entry)> = left
        .iter()
        .filter_map(differing)
        .chain(right.iter().filter_map(only_right))
        .collect();
    for (name, entry) in unknown {
        put(left, &name, entry);
    }
}

/// What is known of a name whose entries differ: at most which kind it is.
fn merged(one: Option<&Entry>, other: Option<&Entry>) -> Entry {
    let global = match (one.map(Entry::global), other.map(Entry::global)) {
        (None, Some(global)) | (Some(global), None) => global,
        (Some(one), Some(other)) if one == other => one,
        _ => None,
    };
    let returning = one.is_some_and(Entry::returning) || other.is_some_and(Entry::returning);
    let words = match (one, other) {
        (Some(one), Some(other)) => one.words().zip(other.words()).map(|(mut one, other)| {
            one.extend(other);
            one
        }),
        (Some(entry), None) | (None, Some(entry)) => entry.words(),
        (None, None) => None,
    };
    Entry::Unknown {
        global,
        returning,
        words,
    }
}

fn apply_entries(target: &mut Entries, before: &Entries, after: &Entries) {
    if before.same(after) {
        return;
    }
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    for name in names {
        match (before.get(name), after.get(name)) {
            (old, new) if old == new => {}
            (_, Some(entry)) => put(target, name, entry.clone()),
            (_, None) if target.contains_key(name) => {
                target.remove(name);
            }
            (_, None) => {}
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Seen {
    regular: BTreeSet<String>,
    global: BTreeSet<String>,
    suffixes: BTreeSet<String>,
    any: bool,
}

impl Seen {
    pub(crate) fn from_table(table: &Table) -> Self {
        let mut seen = Seen {
            any: table.any,
            ..Seen::default()
        };
        for (name, entry) in &table.names {
            let kind = match entry.global() {
                Some(false) => Kind::Regular,
                _ => Kind::Global,
            };
            seen.insert(kind, name);
        }
        for name in table.suffixes.keys() {
            seen.insert(Kind::Suffix, name);
        }
        seen
    }

    pub(crate) fn extend(&mut self, other: Seen) {
        self.regular.extend(other.regular);
        self.global.extend(other.global);
        self.suffixes.extend(other.suffixes);
        self.any |= other.any;
    }

    fn insert(&mut self, kind: Kind, name: &str) {
        let set = match kind {
            Kind::Regular => &mut self.regular,
            Kind::Global => &mut self.global,
            Kind::Suffix => &mut self.suffixes,
        };
        set.insert(name.to_string());
    }

    pub(crate) fn definitions(&self, marker: &str) -> String {
        let line = |flag: &str, name: &str| {
            format!(
                "alias {flag}-- {}\n",
                crate::syntax::quote::word(&format!("{name}={marker}"))
            )
        };
        let regular = self
            .regular
            .iter()
            .filter(|name| !self.global.contains(*name))
            .map(|name| line("", name));
        let global = self.global.iter().map(|name| line("-g ", name));
        let suffixes = self.suffixes.iter().map(|name| line("-s ", name));
        regular.chain(global).chain(suffixes).collect()
    }

    fn names(&self) -> impl Iterator<Item = &String> {
        self.regular
            .iter()
            .chain(&self.global)
            .chain(self.suffixes.iter())
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/eval/alias/mod_tests.rs"]
mod tests;
