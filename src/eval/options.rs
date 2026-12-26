//! The shell options that change what the build evaluates, as far as the build knows them.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::syntax::known::Known;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Opt {
    AllExport,
    BadPattern,
    BareGlobQual,
    BraceCcl,
    CaseGlob,
    CshNullGlob,
    Equals,
    ExtendedGlob,
    FunctionArgZero,
    Glob,
    GlobAssign,
    GlobDots,
    GlobStarShort,
    GlobSubst,
    HashListAll,
    IgnoreBraces,
    KshArrays,
    KshGlob,
    LocalOptions,
    MagicEqualSubst,
    MarkDirs,
    Nomatch,
    NullGlob,
    NumericGlobSort,
    PathDirs,
    RcExpandParam,
    RcQuotes,
    ShFileExpansion,
    ShGlob,
    ShWordSplit,
    Unset,
}

const OPTIONS: &[(&str, Opt, bool)] = &[
    ("allexport", Opt::AllExport, false),
    ("badpattern", Opt::BadPattern, true),
    ("bareglobqual", Opt::BareGlobQual, true),
    ("braceccl", Opt::BraceCcl, false),
    ("caseglob", Opt::CaseGlob, true),
    ("cshnullglob", Opt::CshNullGlob, false),
    ("equals", Opt::Equals, true),
    ("extendedglob", Opt::ExtendedGlob, false),
    ("functionargzero", Opt::FunctionArgZero, true),
    ("glob", Opt::Glob, true),
    ("globassign", Opt::GlobAssign, false),
    ("globdots", Opt::GlobDots, false),
    ("globstarshort", Opt::GlobStarShort, false),
    ("globsubst", Opt::GlobSubst, false),
    ("hashlistall", Opt::HashListAll, true),
    ("ignorebraces", Opt::IgnoreBraces, false),
    ("ksharrays", Opt::KshArrays, false),
    ("kshglob", Opt::KshGlob, false),
    ("localoptions", Opt::LocalOptions, false),
    ("magicequalsubst", Opt::MagicEqualSubst, false),
    ("markdirs", Opt::MarkDirs, false),
    ("nomatch", Opt::Nomatch, true),
    ("nullglob", Opt::NullGlob, false),
    ("numericglobsort", Opt::NumericGlobSort, false),
    ("pathdirs", Opt::PathDirs, false),
    ("rcexpandparam", Opt::RcExpandParam, false),
    ("rcquotes", Opt::RcQuotes, false),
    ("shfileexpansion", Opt::ShFileExpansion, false),
    ("shglob", Opt::ShGlob, false),
    ("shwordsplit", Opt::ShWordSplit, false),
    ("unset", Opt::Unset, true),
];

const SYNONYMS: &[(&str, Opt, bool)] = &[
    ("braceexpand", Opt::IgnoreBraces, false),
    ("dotglob", Opt::GlobDots, true),
];

// options `emulate` without `-R` leaves as they are
const KEPT_BY_EMULATE: &[Opt] = &[Opt::CaseGlob, Opt::HashListAll, Opt::MarkDirs];

// what `emulate sh`, `ksh` and `csh` set otherwise than `emulate zsh`
const SH: &[(Opt, bool)] = &[
    (Opt::BadPattern, false),
    (Opt::BareGlobQual, false),
    (Opt::Equals, false),
    (Opt::FunctionArgZero, false),
    (Opt::GlobSubst, true),
    (Opt::IgnoreBraces, true),
    (Opt::KshArrays, true),
    (Opt::Nomatch, false),
    (Opt::ShFileExpansion, true),
    (Opt::ShGlob, true),
    (Opt::ShWordSplit, true),
];

const KSH: &[(Opt, bool)] = &[
    (Opt::BadPattern, false),
    (Opt::BareGlobQual, false),
    (Opt::Equals, false),
    (Opt::FunctionArgZero, false),
    (Opt::GlobSubst, true),
    (Opt::KshArrays, true),
    (Opt::KshGlob, true),
    (Opt::LocalOptions, true),
    (Opt::Nomatch, false),
    (Opt::ShFileExpansion, true),
    (Opt::ShGlob, true),
    (Opt::ShWordSplit, true),
];

const CSH: &[(Opt, bool)] = &[
    (Opt::BareGlobQual, false),
    (Opt::CshNullGlob, true),
    (Opt::Equals, false),
    (Opt::GlobAssign, true),
    (Opt::GlobSubst, true),
    (Opt::Unset, false),
];

// The emulation `emulate` takes a name for: by its first letter, after an
// `r` for a restricted shell, and zsh's own for any other.
fn mode(name: &str) -> Option<&'static [(Opt, bool)]> {
    let name = name.strip_prefix('r').unwrap_or(name);
    match name.chars().next() {
        Some('s' | 'b') => Some(SH),
        Some('k') => Some(KSH),
        Some('c') => Some(CSH),
        _ => None,
    }
}

impl Emulation {
    /// Whether the emulation is `sh` or `ksh` as `emulate` sets them. An
    /// error ends a file there where it does under zsh's own, and also
    /// where `.` finds no file or a special builtin cannot redirect; every
    /// parameter that is not set reads as empty. Under `csh` reading one
    /// is an error, and of an emulation the build cannot name it knows
    /// neither.
    pub(crate) fn posix(&self) -> bool {
        let Emulation::Set(words) = self else {
            return false;
        };
        let name = words.iter().find(|word| !word.starts_with(['-', '+']));
        let set = name.and_then(|name| mode(name));
        let switched = words.iter().any(|word| word == "-o" || word == "+o");
        !switched && set.is_some_and(|set| !set.contains(&(Opt::Unset, false)))
    }
}

const LETTERS: &[(char, &str)] = &[
    ('0', "correct"),
    ('1', "printexitvalue"),
    ('2', "nobadpattern"),
    ('3', "nonomatch"),
    ('4', "globdots"),
    ('5', "notify"),
    ('6', "bgnice"),
    ('7', "ignoreeof"),
    ('8', "markdirs"),
    ('9', "autolist"),
    ('B', "nobeep"),
    ('C', "noclobber"),
    ('D', "pushdtohome"),
    ('E', "pushdsilent"),
    ('F', "noglob"),
    ('G', "nullglob"),
    ('H', "rmstarsilent"),
    ('I', "ignorebraces"),
    ('J', "autocd"),
    ('K', "nobanghist"),
    ('L', "sunkeyboardhack"),
    ('M', "singlelinezle"),
    ('N', "autopushd"),
    ('O', "correctall"),
    ('P', "rcexpandparam"),
    ('Q', "pathdirs"),
    ('R', "longlistjobs"),
    ('S', "recexact"),
    ('T', "cdablevars"),
    ('U', "mailwarning"),
    ('V', "nopromptcr"),
    ('W', "autoresume"),
    ('X', "listtypes"),
    ('Y', "menucomplete"),
    ('Z', "zle"),
    ('a', "allexport"),
    ('e', "errexit"),
    ('f', "norcs"),
    ('g', "histignorespace"),
    ('h', "histignoredups"),
    ('i', "interactive"),
    ('k', "interactivecomments"),
    ('l', "login"),
    ('m', "monitor"),
    ('n', "noexec"),
    ('p', "privileged"),
    ('r', "restricted"),
    ('s', "shinstdin"),
    ('t', "singlecommand"),
    ('u', "nounset"),
    ('v', "verbose"),
    ('w', "chaselinks"),
    ('x', "xtrace"),
    ('y', "shwordsplit"),
];

type Values = BTreeMap<Opt, Option<bool>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableRead {
    AllStates,
    OnNames,
    OffNames,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    RestoringCode(TableRead),
    OptionNames(TableRead),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub held: Held,
    pub options: Options,
    pub aliases: Option<bool>,
}

/// An emulation other than zsh's own that `emulate` put in effect, or may have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Emulation {
    /// The words `emulate` was given to set it, without its `-L`.
    Set(Rc<[String]>),
    /// One the build cannot name: its words were not read, or paths that set
    /// different ones have joined.
    Unnamed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Options {
    values: Values,
    unknown: bool,
    emulation: Option<Emulation>,
    frames: Vec<(Values, bool, Option<Emulation>)>,
}

impl Options {
    pub(crate) fn get(&self, option: Opt) -> Option<bool> {
        match self.values.get(&option) {
            Some(value) => *value,
            None if self.unknown => None,
            None => Some(default(option)),
        }
    }

    pub(crate) fn known(&self) -> bool {
        !self.unknown
    }

    /// The emulation code runs under here, where it is or may be another
    /// than zsh's own.
    pub(crate) fn emulation(&self) -> Option<&Emulation> {
        self.emulation.as_ref()
    }

    pub(crate) fn forget_all(&mut self) {
        self.values.clear();
        self.unknown = true;
    }

    pub(crate) fn forget(&mut self, name: &str) {
        match lookup(&normalized(name)) {
            Some((option, _)) => {
                self.values.insert(option, None);
            }
            None if name == "*" => self.forget_all(),
            None => {}
        }
    }

    pub(crate) fn switch(&mut self, name: &str, on: bool) {
        if let Some((option, same)) = lookup(&normalized(name)) {
            self.values.insert(option, Some(on == same));
        }
    }

    pub(crate) fn command(&mut self, command: Known, values: &[Option<String>]) {
        if !matches!(
            command,
            Known::Setopt | Known::Unsetopt | Known::Set | Known::Emulate
        ) {
            return;
        }
        let Some(values) = values.iter().cloned().collect::<Option<Vec<String>>>() else {
            if command == Known::Emulate {
                self.emulation = Some(Emulation::Unnamed);
            }
            return self.forget_all();
        };
        match command {
            Known::Setopt | Known::Unsetopt => {
                if values.iter().any(|value| value.starts_with(['-', '+'])) {
                    return self.forget_all();
                }
                for name in &values {
                    self.switch(name, command == Known::Setopt);
                }
            }
            Known::Set => self.set(&values),
            Known::Emulate => self.emulate(&values),
            _ => {}
        }
    }

    /// The options `emulate` runs the code of its `-c` under: those the
    /// `words` in front of the `-c` set. zsh puts every option back when
    /// the code has run, which `resume` does here.
    pub(crate) fn emulate_code(&mut self, words: &[String]) {
        self.emulate(words);
    }

    /// Puts the options back as `saved` has them, for the functions being
    /// run here.
    pub(crate) fn resume(&mut self, saved: &Options) {
        self.values.clone_from(&saved.values);
        self.unknown = saved.unknown;
        self.emulation.clone_from(&saved.emulation);
    }

    fn set(&mut self, values: &[String]) {
        let mut rest = values.iter();
        while let Some(value) = rest.next() {
            match value.as_str() {
                "-o" | "+o" => match rest.next() {
                    Some(name) => self.switch(name, value == "-o"),
                    None => return,
                },
                "-A" | "+A" | "-s" | "+s" | "-" | "--" => return,
                flags if flags.starts_with(['-', '+']) => {
                    for letter in flags.chars().skip(1) {
                        match letter_option(letter) {
                            Some(name) => self.switch(name, flags.starts_with('-')),
                            None => return self.forget_all(),
                        }
                    }
                }
                _ => return,
            }
        }
    }

    fn emulate(&mut self, values: &[String]) {
        let mode = values
            .iter()
            .position(|value| value == "--" || !(value.len() > 1 && value.starts_with('-')));
        let Some(mode) = mode.filter(|mode| values[*mode] != "--") else {
            return;
        };
        let flags: String = values[..mode]
            .iter()
            .flat_map(|value| value.chars().skip(1))
            .collect();
        let lists = flags.contains('l');
        if lists || flags.contains('c') || values[mode + 1..].iter().any(|value| value == "-c") {
            return;
        }
        let other = self::mode(&values[mode]);
        self.emulation = other.map(|_| Emulation::Set(set_by(&flags, &values[mode..])));
        let kept: Values = match flags.contains('R') {
            true => Values::new(),
            false => KEPT_BY_EMULATE
                .iter()
                .map(|option| (*option, self.get(*option)))
                .collect(),
        };
        // under another emulation the options the build has no name for are not zsh's
        self.values.clear();
        self.unknown = other.is_some();
        for (_, option, on) in OPTIONS {
            let set = other.and_then(|set| set.iter().find(|(set, _)| set == option));
            let on = set.map_or(*on, |(_, on)| *on);
            if other.is_some() {
                self.values.insert(*option, Some(on));
            }
        }
        self.values.extend(kept);
        let mut rest = values[mode + 1..].iter();
        while let Some(value) = rest.next() {
            match (value.as_str(), rest.next()) {
                ("-o" | "+o", Some(name)) => self.switch(name, value == "-o"),
                _ => self.forget_all(),
            }
        }
        if flags.contains('L') {
            self.values.insert(Opt::LocalOptions, Some(true));
        }
    }

    pub(crate) fn merge(&mut self, other: &Options) {
        let values = OPTIONS
            .iter()
            .map(|(_, option, _)| {
                let value = self.get(*option);
                (
                    *option,
                    (value == other.get(*option)).then_some(value).flatten(),
                )
            })
            .collect();
        self.values = values;
        self.unknown |= other.unknown;
        self.emulation = match (self.emulation.take(), &other.emulation) {
            (None, theirs) => theirs.clone(),
            (mine, None) => mine,
            (mine, theirs) if mine.as_ref() == theirs.as_ref() => mine,
            (Some(_), Some(_)) => Some(Emulation::Unnamed),
        };
    }

    pub(crate) fn restore(&mut self, saved: &Options, table: TableRead) {
        if table == TableRead::AllStates {
            self.values.clone_from(&saved.values);
            self.unknown = saved.unknown;
            return;
        }
        let listed = table == TableRead::OnNames;
        for (_, option, _) in OPTIONS {
            match saved.get(*option) {
                Some(on) if on == listed => {
                    self.values.insert(*option, Some(on));
                }
                Some(_) => {}
                None => {
                    self.values.insert(*option, None);
                }
            }
        }
        self.unknown |= saved.unknown;
    }

    pub(crate) fn push_frame(&mut self) {
        let emulation = self.emulation.clone();
        self.frames
            .push((self.values.clone(), self.unknown, emulation));
    }

    pub(crate) fn pop_frame(&mut self) {
        let Some((values, unknown, emulation)) = self.frames.pop() else {
            return;
        };
        let saved = Options {
            values,
            unknown,
            emulation,
            frames: Vec::new(),
        };
        match self.get(Opt::LocalOptions) {
            Some(true) => self.resume(&saved),
            Some(false) => {}
            None => self.merge(&saved),
        }
    }
}

// the words that set an emulation again: `-R` when it was given, the mode, and what follows it
fn set_by(flags: &str, from_mode: &[String]) -> Rc<[String]> {
    let reset = flags.contains('R').then(|| "-R".to_string());
    reset.into_iter().chain(from_mode.iter().cloned()).collect()
}

pub(crate) fn table_read(expansion: &str) -> Option<TableRead> {
    let inner = expansion.strip_prefix("${")?.strip_suffix('}')?;
    let (flags, rest) = match inner.strip_prefix('(') {
        Some(rest) => rest.split_at(flags_end(rest)?),
        None => ("", inner),
    };
    let rest = rest.strip_prefix(')').unwrap_or(rest);
    if rest.starts_with("${") {
        let joins = flags.is_empty() || flags == "@" || joined(flags);
        return table_read(rest).filter(|_| joins);
    }
    let subscript = rest.strip_prefix("options")?;
    let letters: String = flags.chars().filter(|c| *c != '@').collect();
    match (letters.as_str(), subscript) {
        ("kv" | "vk", "" | "[@]" | "[*]") => Some(TableRead::AllStates),
        ("k", "[(R)on]") => Some(TableRead::OnNames),
        ("k", "[(R)off]") => Some(TableRead::OffNames),
        _ => None,
    }
}

fn flags_end(flags: &str) -> Option<usize> {
    let mut chars = flags.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            ')' => return Some(at),
            'j' | 's' => {
                let (_, delimiter) = chars.next()?;
                chars.find(|(_, c)| *c == delimiter)?;
            }
            _ => {}
        }
    }
    None
}

fn joined(flags: &str) -> bool {
    let Some(rest) = flags.strip_prefix('@').unwrap_or(flags).strip_prefix('j') else {
        return false;
    };
    let mut chars = rest.chars();
    chars
        .next()
        .is_some_and(|delimiter| chars.as_str().ends_with(delimiter) && !chars.as_str().is_empty())
}

pub(crate) fn letter_option(letter: char) -> Option<&'static str> {
    LETTERS
        .iter()
        .find(|(found, _)| *found == letter)
        .map(|(_, name)| *name)
}

fn default(option: Opt) -> bool {
    OPTIONS
        .iter()
        .find(|(_, known, _)| *known == option)
        .is_some_and(|(_, _, on)| *on)
}

fn normalized(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn lookup(name: &str) -> Option<(Opt, bool)> {
    let named = |name: &str| {
        OPTIONS
            .iter()
            .find(|(known, _, _)| *known == name)
            .map(|(_, option, _)| (*option, true))
            .or_else(|| {
                SYNONYMS
                    .iter()
                    .find(|(known, _, _)| *known == name)
                    .map(|(_, option, same)| (*option, *same))
            })
    };
    named(name).or_else(|| {
        let (option, same) = named(name.strip_prefix("no")?)?;
        Some((option, !same))
    })
}

#[cfg(test)]
#[path = "../../tests/unit/eval/options_tests.rs"]
mod tests;
