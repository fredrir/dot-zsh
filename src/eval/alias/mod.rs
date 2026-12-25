//! Aliases zsh expands as it parses the sources, for the build to expand in
//! the bundle: wordcode from `zcompile -U` expands none, and a bundle read as
//! text could expand a word again, so such words are quoted.

mod plan;

use std::collections::{BTreeMap, BTreeSet};

pub(crate) use plan::{Left, apply, mentioned, mentioned_anywhere, plan};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Known {
        text: String,
        global: bool,
    },
    // `returning`: a text the alias may have could run `return`
    Unknown {
        global: Option<bool>,
        returning: bool,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Table {
    names: BTreeMap<String, Entry>,
    suffixes: BTreeMap<String, Entry>,
    any: bool,
    pub option: Option<bool>,
}

impl Default for Table {
    fn default() -> Self {
        Self {
            names: BTreeMap::new(),
            suffixes: BTreeMap::new(),
            any: false,
            option: Some(true),
        }
    }
}

const COMMAND_ENDS: [char; 7] = [';', '&', '|', '(', ')', '{', '\n'];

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
            },
            |text| Entry::Known { text, global },
        );
        match kind {
            Kind::Suffix => self.suffixes.insert(name.to_string(), entry),
            _ => self.names.insert(name.to_string(), entry),
        };
    }

    pub(crate) fn remove(&mut self, suffix: bool, name: &str) {
        match suffix {
            true => self.suffixes.remove(name),
            false => self.names.remove(name),
        };
    }

    pub(crate) fn remove_where(&mut self, suffix: bool, matches: impl Fn(&str) -> bool) {
        let table = if suffix {
            &mut self.suffixes
        } else {
            &mut self.names
        };
        table.retain(|name, _| !matches(name));
    }

    pub(crate) fn maybe_remove(&mut self, suffix: bool, name: &str) {
        let table = if suffix {
            &mut self.suffixes
        } else {
            &mut self.names
        };
        if let Some(entry) = table.get_mut(name) {
            *entry = Entry::Unknown {
                global: entry.global(),
                returning: entry.returning(),
            };
        }
    }

    pub(crate) fn forget(&mut self, name: &str) {
        let unknown = Entry::Unknown {
            global: None,
            returning: true,
        };
        self.names.insert(name.to_string(), unknown.clone());
        self.suffixes.insert(name.to_string(), unknown);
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

fn merge_entries(left: &mut BTreeMap<String, Entry>, right: &BTreeMap<String, Entry>) {
    let names: BTreeSet<String> = left.keys().chain(right.keys()).cloned().collect();
    for name in names {
        let (one, other) = (left.get(&name), right.get(&name));
        if one == other {
            continue;
        }
        let global = match (one.map(Entry::global), other.map(Entry::global)) {
            (None, Some(global)) | (Some(global), None) => global,
            (Some(one), Some(other)) if one == other => one,
            _ => None,
        };
        let returning = one.is_some_and(Entry::returning) || other.is_some_and(Entry::returning);
        left.insert(name, Entry::Unknown { global, returning });
    }
}

fn apply_entries(
    target: &mut BTreeMap<String, Entry>,
    before: &BTreeMap<String, Entry>,
    after: &BTreeMap<String, Entry>,
) {
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    for name in names {
        match (before.get(name), after.get(name)) {
            (old, new) if old == new => {}
            (_, Some(entry)) => {
                target.insert(name.clone(), entry.clone());
            }
            (_, None) => {
                target.remove(name);
            }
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
