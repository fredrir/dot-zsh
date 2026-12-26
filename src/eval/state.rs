//! What is known about the shell at a point in the startup sequence.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use glob::Pattern;

use super::expand::{Env, Var};
use super::options::{Emulation, Opt, Options, Snapshot};
use super::search::{Held, Search};
use super::shared::Shared;
use crate::exec::observe;
use crate::syntax::List;

const SPECIAL: &[&str] = &[
    "_",
    "argv",
    "aliases",
    "builtins",
    "cdpath",
    "commands",
    "dirstack",
    "dis_aliases",
    "dis_builtins",
    "dis_functions",
    "dis_functions_source",
    "dis_galiases",
    "dis_patchars",
    "dis_reswords",
    "dis_saliases",
    "epochtime",
    "errnos",
    "fignore",
    "fpath",
    "funcfiletrace",
    "funcsourcetrace",
    "funcstack",
    "functions",
    "functions_source",
    "functrace",
    "galiases",
    "histchars",
    "history",
    "historywords",
    "jobdirs",
    "jobstates",
    "jobtexts",
    "keymaps",
    "mailpath",
    "manpath",
    "mapfile",
    "match",
    "mbegin",
    "mend",
    "module_path",
    "modules",
    "nameddirs",
    "options",
    "parameters",
    "patchars",
    "path",
    "pipestatus",
    "prompt",
    "psvar",
    "reswords",
    "saliases",
    "signals",
    "status",
    "sysparams",
    "terminfo",
    "termcap",
    "userdirs",
    "usergroups",
    "watch",
    "widgets",
    "zsh_eval_context",
    "zsh_scheduled_events",
];

// lower-case names the environment holds by convention
const ENVIRONMENT: &[&str] = &[
    "all_proxy",
    "ftp_proxy",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

/// The arrays of functions zsh calls while startup code runs: a change of
/// directory runs those `chpwd_functions` names.
pub(crate) const HOOK_ARRAYS: &[&str] = &["chpwd_functions"];

const TIED: &[(&str, &str)] = &[
    ("CDPATH", "cdpath"),
    ("FIGNORE", "fignore"),
    ("FPATH", "fpath"),
    ("MAILPATH", "mailpath"),
    ("MANPATH", "manpath"),
    ("MODULE_PATH", "module_path"),
    ("PSVAR", "psvar"),
    ("ZSH_EVAL_CONTEXT", "zsh_eval_context"),
];

/// The emulation a function was defined under, which says what code may
/// follow its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Under {
    /// zsh's own, outside any code `emulate` ran.
    Own,
    /// zsh's own, in code `emulate` ran: zsh sets the options of that
    /// emulation again wherever the function is called, and the build reads
    /// a body by the options of its call.
    Code,
    /// Another emulation: the build reads the body only for the names it
    /// may set, and only where that emulation is in effect.
    Other(Emulation),
}

#[derive(Debug, Clone)]
pub(crate) struct Function {
    pub file: PathBuf,
    pub fingerprint: u64,
    pub body: Rc<[List]>,
    pub under: Under,
}

impl PartialEq for Function {
    fn eq(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint
            && self.file == other.file
            && self.under == other.under
    }
}

impl Eq for Function {}

// more bodies than this for one name are not worth following one by one
const BODIES: usize = 4;

/// What a name is where the paths that reach a place do not agree on it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Perhaps {
    /// The bodies the function may have, each one the build has read.
    pub bodies: Vec<Function>,
    /// Whether it may be a function the build has not read.
    pub unread: bool,
    /// Whether it may be no function at all.
    pub absent: bool,
}

impl Perhaps {
    fn join(mut self, other: Perhaps) -> Perhaps {
        for body in other.bodies {
            if !self.bodies.contains(&body) {
                self.bodies.push(body);
            }
        }
        self.unread |= other.unread || self.bodies.len() > BODIES;
        self.absent |= other.absent;
        if self.unread {
            self.bodies.clear();
        }
        self.bodies
            .sort_by(|a, b| (a.fingerprint, &a.file).cmp(&(b.fingerprint, &b.file)));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Attribute {
    Unique,
    Transformed,
    Readonly,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Names {
    names: Shared<BTreeSet<String>>,
    any: bool,
}

impl Names {
    fn insert(&mut self, name: String) -> bool {
        !self.names.contains(&name) && self.names.insert(name)
    }

    fn remove(&mut self, name: &str) -> bool {
        self.names.contains(name) && self.names.remove(name)
    }

    fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    fn covers(&self, name: &str) -> bool {
        self.any || self.contains(name)
    }

    fn iter(&self) -> impl Iterator<Item = &String> {
        self.names.iter()
    }

    fn clear(&mut self) {
        empty(&mut self.names);
    }

    fn extend(&mut self, names: impl IntoIterator<Item = String>) {
        for name in names {
            self.insert(name);
        }
    }

    fn merge(&mut self, other: &Names) {
        if !self.names.same(&other.names) {
            let missing: Vec<&String> = other.iter().filter(|name| !self.contains(name)).collect();
            self.extend(missing.into_iter().cloned());
        }
        self.any |= other.any;
    }
}

fn empty<T: Default + PartialEq>(shared: &mut Shared<T>) {
    if **shared != T::default() {
        *shared = Shared::default();
    }
}

fn forget_name(names: &mut Shared<BTreeSet<String>>, name: &str) {
    if names.contains(name) {
        names.remove(name);
    }
}

// every name of `other` is added to `names`
fn join(names: &mut Shared<BTreeSet<String>>, other: &Shared<BTreeSet<String>>) {
    if names.same(other) {
        return;
    }
    let missing: Vec<&String> = other.iter().filter(|name| !names.contains(*name)).collect();
    for name in missing {
        names.insert(name.clone());
    }
}

fn forget_key<V: Clone>(map: &mut Shared<BTreeMap<String, V>>, name: &str) {
    if map.contains_key(name) {
        map.remove(name);
    }
}

fn put<V: Clone + PartialEq>(map: &mut Shared<BTreeMap<String, V>>, name: &str, value: V) {
    if map.get(name) != Some(&value) {
        map.insert(name.to_string(), value);
    }
}

fn keep_where<V: Clone>(map: &mut Shared<BTreeMap<String, V>>, keep: impl Fn(&String, &V) -> bool) {
    if map.iter().any(|(name, value)| !keep(name, value)) {
        map.retain(|name, value| keep(name, value));
    }
}

impl FromIterator<String> for Names {
    fn from_iter<I: IntoIterator<Item = String>>(names: I) -> Self {
        Self {
            names: names.into_iter().collect(),
            any: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Saved {
    var: Var,
    exported: bool,
    attribute: Option<Attribute>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Frame {
    locals: BTreeMap<String, Saved>,
    // names local on one path only, or saved from other values on each
    partly: BTreeSet<String>,
    positional: Option<Vec<String>>,
    zero: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct State {
    vars: Shared<BTreeMap<String, Var>>,
    shapes: Shared<BTreeMap<String, String>>,
    snapshots: Shared<BTreeMap<String, Snapshot>>,
    causes: Shared<BTreeMap<String, BTreeSet<String>>>,
    // every word a hook array may hold, where its value is not known
    members: Shared<BTreeMap<String, BTreeSet<String>>>,
    ambient: Shared<BTreeMap<String, Option<String>>>,
    forgotten: bool,
    exported: Names,
    // names exported on one path and not on another
    perhaps_exported: Shared<BTreeSet<String>>,
    attributes: Shared<BTreeMap<String, Attribute>>,
    pub options: Options,
    host: Shared<String>,
    path: Option<Search>,
    pub functions: Shared<BTreeMap<String, Function>>,
    opaque: Names,
    // names the paths do not agree on: a function on one and none on another, or one of several bodies
    perhaps: Shared<BTreeMap<String, Perhaps>>,
    // the statement after which any name may be a function
    any_function_since: Option<String>,
    // the names that are aliases on every path; `alias_table` has the rest
    pub aliases: Shared<BTreeSet<String>>,
    pub alias_table: super::alias::Table,
    pub omz_alias_styles: bool,
    styles: Names,
    frames: Vec<Frame>,
    zero: Option<String>,
}

impl State {
    pub(crate) fn new(
        ambient: BTreeMap<String, Option<String>>,
        host: String,
        path: Vec<PathBuf>,
    ) -> Self {
        Self {
            vars: Shared::default(),
            shapes: Shared::default(),
            snapshots: Shared::default(),
            causes: Shared::default(),
            members: Shared::default(),
            forgotten: false,
            exported: ambient
                .iter()
                .filter(|(_, value)| value.is_some())
                .map(|(name, _)| name.clone())
                .collect(),
            perhaps_exported: Shared::default(),
            attributes: Shared::default(),
            options: Options::default(),
            ambient: ambient.into(),
            host: host.into(),
            path: Some(Search::started(path)),
            functions: Shared::default(),
            opaque: Names::default(),
            perhaps: Shared::default(),
            any_function_since: None,
            aliases: Shared::default(),
            alias_table: super::alias::Table::default(),
            omz_alias_styles: false,
            styles: Names::default(),
            frames: Vec::new(),
            zero: None,
        }
    }

    pub(crate) fn set(&mut self, name: &str, value: Var) {
        let value = self.stored(name, value, self.emulated());
        self.keep(name, value);
    }

    /// Gives a parameter a word the build read itself, as a loop over the
    /// files a pattern names does: zsh assigns it that word under any
    /// emulation.
    pub(crate) fn set_word(&mut self, name: &str, word: String) {
        let value = self.stored(name, Var::Scalar(word), false);
        self.keep(name, value);
    }

    fn keep(&mut self, name: &str, value: Var) {
        forget_key(&mut self.shapes, name);
        forget_key(&mut self.snapshots, name);
        forget_key(&mut self.causes, name);
        forget_key(&mut self.members, name);
        if name == "argv" {
            self.set_positional(None);
        }
        match self.options.get(Opt::AllExport) {
            _ if value == Var::Unset => {
                self.export(name, false);
                forget_key(&mut self.attributes, name);
            }
            Some(true) => self.export(name, true),
            Some(false) => {}
            None => self.exported.any = true,
        }
        if name == "PATH" || name == "path" {
            self.path = Search::whole(&value);
            return;
        }
        if let Some(partner) = partner(name) {
            put(&mut self.vars, partner, Var::Unknown);
        }
        put(&mut self.vars, name, value);
    }

    // under another emulation the build reads which names are assigned, not what to
    fn stored(&self, name: &str, value: Var, emulated: bool) -> Var {
        let attribute = match self.attributes.get(name) {
            _ if emulated => Some(Attribute::Transformed),
            Some(attribute) => Some(*attribute),
            None if self.forgotten => Some(Attribute::Transformed),
            None => None,
        };
        match (attribute, value) {
            (_, Var::Unset) => Var::Unset,
            (Some(Attribute::Unique), Var::Array(values)) => {
                let mut seen = BTreeSet::new();
                Var::Array(
                    values
                        .into_iter()
                        .filter(|value| seen.insert(value.clone()))
                        .collect(),
                )
            }
            (Some(Attribute::Unique), Var::Scalar(value)) if partner(name).is_some() => {
                let mut seen = BTreeSet::new();
                let parts: Vec<&str> = value.split(':').filter(|part| seen.insert(*part)).collect();
                Var::Scalar(parts.join(":"))
            }
            (None | Some(Attribute::Unique), value) => value,
            (Some(_), _) => Var::Unknown,
        }
    }

    pub(crate) fn readonly(&self, name: &str) -> bool {
        self.attributes.get(name) == Some(&Attribute::Readonly)
    }

    pub(crate) fn mark(&mut self, name: &str, attribute: Attribute) {
        let names = [Some(name), partner(name)];
        for name in names.into_iter().flatten() {
            let strongest = strongest(self.attributes.get(name).copied(), attribute);
            put(&mut self.attributes, name, strongest);
            let current = self.var(name);
            // no directory is found sooner or later for being listed once
            let searched = matches!(name, "PATH" | "path") && attribute == Attribute::Unique;
            if attribute != Attribute::Readonly && !(searched && current == Var::Unknown) {
                let value = self.stored(name, current, self.emulated());
                self.restore(name, value);
            }
        }
    }

    fn restore(&mut self, name: &str, value: Var) {
        forget_key(&mut self.snapshots, name);
        forget_key(&mut self.causes, name);
        forget_key(&mut self.members, name);
        match name {
            "PATH" | "path" => self.path = Search::whole(&value),
            _ => put(&mut self.vars, name, value),
        }
    }

    pub(crate) fn export(&mut self, name: &str, exported: bool) {
        match exported {
            true => self.exported.insert(name.to_string()),
            false => self.exported.remove(name),
        };
        forget_name(&mut self.perhaps_exported, name);
    }

    /// The names that are or may be exported.
    pub(crate) fn exported(&self) -> impl Iterator<Item = &str> {
        self.exported.iter().map(String::as_str)
    }

    /// Whether the build knows what a command started here would be given:
    /// a name exported on one path only is no matter while it has no value
    /// the build would pass on.
    pub(crate) fn exports_known(&self) -> bool {
        let passed = |name: &String| matches!(self.var(name), Var::Scalar(_));
        !self.exported.any && !self.perhaps_exported.iter().any(passed)
    }

    /// Every word a hook array may hold: the words of its value, or where
    /// the build does not know the value, the words of every value the
    /// paths that lead here gave it. None where code the build did not
    /// follow may have added to it.
    pub(crate) fn members(&self, name: &str) -> Option<BTreeSet<String>> {
        match self.var(name) {
            Var::Array(words) => Some(words.into_iter().collect()),
            Var::Scalar(word) => Some(BTreeSet::from([word])),
            Var::Unset => Some(BTreeSet::new()),
            Var::Unknown => self.members.get(name).cloned(),
        }
    }

    /// Notes what a hook array may hold behind an assignment that left its
    /// value unknown.
    pub(crate) fn hold(&mut self, name: &str, members: BTreeSet<String>) {
        if HOOK_ARRAYS.contains(&name) && self.vars.get(name) == Some(&Var::Unknown) {
            put(&mut self.members, name, members);
        }
    }

    pub(crate) fn forget(&mut self, name: &str) {
        self.set(name, Var::Unknown);
        if name.split('[').next() == Some("commands") {
            self.path = None;
        }
    }

    pub(crate) fn shape(&self, name: &str) -> Option<&str> {
        self.shapes.get(name).map(String::as_str)
    }

    pub(crate) fn set_shape(&mut self, name: &str, shape: String) {
        if self.vars.get(name) == Some(&Var::Unknown) {
            put(&mut self.shapes, name, shape);
        }
    }

    pub(crate) fn root_causes(&self, name: &str) -> BTreeSet<String> {
        match self.causes.get(name) {
            Some(roots) => roots.clone(),
            None => BTreeSet::from([name.to_string()]),
        }
    }

    pub(crate) fn set_causes(&mut self, name: &str, from: &[String]) {
        if self.vars.get(name) == Some(&Var::Unknown) {
            let roots = from
                .iter()
                .flat_map(|cause| self.root_causes(cause))
                .collect();
            put(&mut self.causes, name, roots);
        }
    }

    pub(crate) fn snapshot(&self, name: &str) -> Option<&Snapshot> {
        self.snapshots.get(name)
    }

    pub(crate) fn set_snapshot(&mut self, name: &str, snapshot: Snapshot) {
        if self.vars.get(name) == Some(&Var::Unknown) {
            put(&mut self.snapshots, name, snapshot);
        }
    }

    pub(crate) fn define_style(&mut self, style: Option<&str>) {
        match style {
            Some(style) => {
                self.styles.insert(style.to_string());
            }
            None => self.styles.any = true,
        }
    }

    pub(crate) fn unset_style(&self, style: &str) -> bool {
        !self.styles.covers(style)
    }

    pub(crate) fn unset_matching(&mut self, matches: impl Fn(&str) -> bool) {
        let names: Vec<String> = self
            .vars
            .keys()
            .chain(self.ambient.keys())
            .chain(["PATH".to_string(), "path".to_string()].iter())
            .filter(|name| matches(name))
            .cloned()
            .collect();
        for name in names {
            self.set(&name, Var::Unset);
        }
    }

    pub(crate) fn knows(&self) -> bool {
        !self.forgotten
    }

    /// Whether another emulation than zsh's is or may be in effect here.
    pub(crate) fn emulated(&self) -> bool {
        self.options.emulation().is_some()
    }

    /// Whether nothing the build followed has assigned or unset the parameter since zsh started.
    pub(crate) fn untouched(&self, name: &str) -> bool {
        !self.forgotten && !self.vars.contains_key(name)
    }

    pub(crate) fn forget_vars(&mut self) {
        empty(&mut self.vars);
        empty(&mut self.shapes);
        empty(&mut self.snapshots);
        empty(&mut self.causes);
        empty(&mut self.members);
        self.forgotten = true;
        self.path = None;
        self.exported.any = true;
        self.set_positional(None);
    }

    pub(crate) fn define_function(&mut self, name: &str, function: Function) {
        self.opaque.remove(name);
        forget_key(&mut self.perhaps, name);
        self.functions.insert(name.to_string(), function);
    }

    pub(crate) fn define_opaque(&mut self, name: &str) {
        forget_key(&mut self.functions, name);
        forget_key(&mut self.perhaps, name);
        self.opaque.insert(name.to_string());
    }

    /// `autoload name` defines a function only where there is none: where
    /// the name may be none, it is now one the build has not read.
    pub(crate) fn autoload(&mut self, name: &str) {
        if !self.functions.contains_key(name) && !self.opaque(name, true) {
            self.define_opaque(name);
        }
    }

    /// Whether the build has met `name` as a function on some path that
    /// leads here.
    pub(crate) fn met_function(&self, name: &str) -> bool {
        self.functions.contains_key(name)
            || self.opaque.contains(name)
            || self.perhaps.contains_key(name)
    }

    /// Every name that is a function or may be one.
    pub(crate) fn function_names(&self) -> Vec<String> {
        let read = self.functions.keys();
        let rest = self.opaque.iter().chain(self.perhaps.keys());
        read.chain(rest).cloned().collect()
    }

    pub(crate) fn remove_function(&mut self, name: &str) {
        forget_key(&mut self.functions, name);
        forget_key(&mut self.perhaps, name);
        self.opaque.remove(name);
    }

    // what the paths that joined here made of the name between them
    fn define_perhaps(&mut self, name: &str, perhaps: Perhaps) {
        match (perhaps.bodies.as_slice(), perhaps.unread, perhaps.absent) {
            ([body], false, false) => self.define_function(name, body.clone()),
            ([], false, true) => self.remove_function(name),
            (_, true, false) => self.define_opaque(name),
            _ => {
                forget_key(&mut self.functions, name);
                self.opaque.remove(name);
                put(&mut self.perhaps, name, perhaps);
            }
        }
    }

    // every case of the name on the paths that reach this place
    fn cases(&self, name: &str) -> Perhaps {
        let one = |bodies, unread, absent| Perhaps {
            bodies,
            unread,
            absent,
        };
        match (self.functions.get(name), self.perhaps.get(name)) {
            (Some(function), _) => one(vec![function.clone()], false, false),
            (None, _) if self.opaque.contains(name) => one(Vec::new(), true, false),
            (None, Some(perhaps)) => perhaps.clone(),
            (None, None) => one(Vec::new(), false, true),
        }
    }

    /// The cases of a name the paths do not agree on, when the build has
    /// read the body of each: a call of it runs one of them, or what the
    /// name is with no function.
    pub(crate) fn perhaps(&self, name: &str) -> Option<&Perhaps> {
        self.perhaps.get(name).filter(|perhaps| !perhaps.unread)
    }

    pub(crate) fn forget_functions(&mut self) {
        if !self.functions.is_empty() {
            self.functions = Shared::default();
        }
        self.opaque.clear();
        empty(&mut self.perhaps);
        self.opaque.any = true;
    }

    /// Whether `name` is a function the build has not read as one body.
    /// With `read`, only when it is a function on every path; without, also
    /// when it may be one. One whose body code here may not follow is not
    /// read either.
    pub(crate) fn opaque(&self, name: &str, read: bool) -> bool {
        let perhaps = self.perhaps.get(name);
        let unfollowed = |function: &Function| !self.follows(function);
        self.opaque.contains(name)
            || self.functions.get(name).is_some_and(unfollowed)
            || perhaps.is_some_and(|perhaps| !perhaps.absent)
            || (!read && (self.opaque.any || perhaps.is_some()))
    }

    /// Whether code here may follow the body of `function`: one defined
    /// under zsh's own emulation where that is in effect, and one defined
    /// under another where that same one is.
    pub(crate) fn follows(&self, function: &Function) -> bool {
        match &function.under {
            Under::Own => !self.emulated(),
            Under::Code | Under::Other(Emulation::Unnamed) => false,
            Under::Other(emulation) => self.options.emulation() == Some(emulation),
        }
    }

    /// Notes that `name` may have been made a function the build has not
    /// read, or removed, by code that ran elsewhere.
    pub(crate) fn may_be_function(&mut self, name: &str) {
        let elsewhere = Perhaps {
            bodies: Vec::new(),
            unread: true,
            absent: true,
        };
        let cases = self.cases(name).join(elsewhere);
        self.define_perhaps(name, cases);
    }

    pub(crate) fn any_function(&self) -> bool {
        self.opaque.any
    }

    /// The statement after which any name may be a function, where one is known.
    pub(crate) fn any_function_since(&self) -> Option<&str> {
        self.any_function_since.as_deref()
    }

    pub(crate) fn any_function_from(&mut self, statement: String) {
        self.any_function_since.get_or_insert(statement);
    }

    pub(crate) fn prepend_path(&mut self, dirs: &[PathBuf]) {
        if let Some(path) = &mut self.path {
            path.prepend(dirs);
        }
    }

    /// The search path, for a value that names the one it replaces.
    pub(crate) fn search(&self) -> Option<&Search> {
        self.path.as_ref()
    }

    /// `PATH` as a command the build runs sees it, where the build knows one.
    pub(crate) fn followed_path(&self) -> Option<String> {
        self.path.as_ref()?.followed()
    }

    /// Takes the search path such a value makes; the parameter is assigned as `set` does it.
    pub(crate) fn set_search(&mut self, name: &str, search: Search) {
        let plain = matches!(self.attributes.get(name), None | Some(Attribute::Unique));
        self.set(name, Var::Unknown);
        self.path = plain.then_some(search);
    }

    #[allow(clippy::option_option)]
    pub(crate) fn command(&self, name: &str) -> Option<Option<PathBuf>> {
        if name.contains('/') {
            if self.options.get(Opt::PathDirs) != Some(false) {
                return None;
            }
            let path = PathBuf::from(name);
            return Some(is_executable(&path).then_some(path));
        }
        self.path.as_ref()?.first(|dir| {
            let candidate = dir.join(name);
            match is_executable(&candidate) {
                true => Held::Answer(candidate),
                false => Held::Nothing,
            }
        })
    }

    /// What zsh's command table holds for `name` once it has scanned the search
    /// path: the first directory that lists the name, given only when that entry
    /// is also the file zsh would run, so the answer is the same however the
    /// table came to hold it. `None` when the two differ, or when the build does
    /// not know the search path or that zsh scans all of it.
    #[allow(clippy::option_option)]
    pub(crate) fn listed(&self, name: &str) -> Option<Option<String>> {
        self.tabled(self.path.as_ref()?, name, |file| file)
    }

    /// Whether the table lists the name, also where the paths through the
    /// code would each find it in another file.
    pub(crate) fn lists(&self, name: &str) -> Option<bool> {
        let found = self.tabled(self.path.as_ref()?, name, |_| ())?;
        Some(found.is_some())
    }

    /// `listed` among the directories compiled code put ahead of what the
    /// shell starts with: the file is the one whatever it starts with.
    pub(crate) fn listed_ahead(&self, name: &str) -> Option<String> {
        let ahead = self.path.as_ref()?.ahead();
        self.tabled(&ahead, name, |file| file)?
    }

    #[allow(clippy::option_option)]
    fn tabled<T: PartialEq>(
        &self,
        search: &Search,
        name: &str,
        answer: impl Fn(String) -> T,
    ) -> Option<Option<T>> {
        let scans = self.options.get(Opt::HashListAll) == Some(true);
        if name.is_empty() || name.contains('/') || !scans {
            return None;
        }
        search.first(|dir| {
            let Some(dir) = dir.to_str().filter(|dir| dir.starts_with('/')) else {
                return match dir.to_str() {
                    Some(_) => Held::Nothing,
                    None => Held::Unsure,
                };
            };
            let file = format!("{dir}/{name}");
            match absent(Path::new(&file)) {
                Some(true) => Held::Nothing,
                Some(false) if runs(dir, name, &file) => Held::Answer(answer(file)),
                _ => Held::Unsure,
            }
        })
    }

    pub(crate) fn push_frame(&mut self) {
        self.frames.push(Frame {
            locals: BTreeMap::new(),
            partly: BTreeSet::new(),
            positional: None,
            zero: self.zero.take(),
        });
        self.options.push_frame();
    }

    pub(crate) fn set_zero(&mut self, zero: Option<String>) -> Option<String> {
        std::mem::replace(&mut self.zero, zero)
    }

    pub(crate) fn set_positional(&mut self, values: Option<Vec<String>>) {
        if let Some(frame) = self.frames.last_mut() {
            frame.positional = values;
        }
    }

    fn positional(&self, name: &str) -> Var {
        let values = self
            .frames
            .last()
            .and_then(|frame| frame.positional.as_ref());
        match (values, name.parse::<usize>()) {
            (_, Ok(0)) if self.options.get(Opt::FunctionArgZero) == Some(true) => {
                self.zero.clone().map_or(Var::Unknown, Var::Scalar)
            }
            (_, Ok(0) | Err(_)) | (None, _) => Var::Unknown,
            (Some(values), Ok(index)) => values
                .get(index - 1)
                .map_or(Var::Unset, |value| Var::Scalar(value.clone())),
        }
    }

    pub(crate) fn declare_local(&mut self, name: &str) {
        let saved = Saved {
            var: self.var(name),
            exported: self.exported.contains(name),
            attribute: self.attributes.get(name).copied(),
        };
        if let Some(frame) = self.frames.last_mut() {
            frame.locals.entry(name.to_string()).or_insert(saved);
            self.export(name, false);
            forget_key(&mut self.attributes, name);
        }
    }

    pub(crate) fn in_function(&self) -> bool {
        !self.frames.is_empty()
    }

    /// Whether `name` is local to a function being run, on every path.
    pub(crate) fn is_local(&self, name: &str) -> bool {
        let local = |frame: &Frame| frame.locals.contains_key(name) && !frame.partly.contains(name);
        self.frames.iter().any(local)
    }

    pub(crate) fn pop_frame(&mut self) {
        let Some(frame) = self.frames.pop() else {
            return;
        };
        self.zero = frame.zero;
        for (name, saved) in frame.locals {
            if frame.partly.contains(&name) {
                self.end_partly_local(&name, &saved);
                continue;
            }
            match saved.attribute {
                Some(attribute) => put(&mut self.attributes, &name, attribute),
                None => forget_key(&mut self.attributes, &name),
            }
            self.restore(&name, saved.var);
            self.export(&name, saved.exported);
        }
        self.options.pop_frame();
    }

    // where the name was local the caller's comes back, elsewhere the
    // caller's is what the function left: which, the build does not know
    fn end_partly_local(&mut self, name: &str, saved: &Saved) {
        if self.attributes.get(name).copied() != saved.attribute {
            put(&mut self.attributes, name, Attribute::Transformed);
        }
        self.restore(name, Var::Unknown);
        if self.exported.contains(name) != saved.exported {
            self.exported.insert(name.to_string());
            self.perhaps_exported.insert(name.to_string());
        }
    }

    pub(crate) fn merge(&mut self, other: &State) {
        if self.forgotten != other.forgotten {
            self.forget_vars();
        }
        for (frame, other) in self.frames.iter_mut().zip(&other.frames) {
            if frame.positional != other.positional {
                frame.positional = None;
            }
            frame.merge_locals(other);
        }
        if self.zero != other.zero {
            self.zero = None;
        }
        let held = self.held_by_either(other);
        for name in self.unsettled(other) {
            self.merge_var(&name, other);
        }
        for (name, members) in held {
            forget_key(&mut self.members, name);
            if let Some(members) = members {
                self.hold(name, members);
            }
        }
        if self.path != other.path {
            self.path = match (&self.path, &other.path) {
                (Some(mine), Some(theirs)) => mine.join(theirs),
                _ => None,
            };
        }
        self.merge_exported(other);
        self.merge_attributes(other);
        self.options.merge(&other.options);
        self.merge_functions(other);
        if self.any_function_since.is_none() {
            self.any_function_since
                .clone_from(&other.any_function_since);
        }
        if !self.aliases.same(&other.aliases)
            && self
                .aliases
                .iter()
                .any(|name| !other.aliases.contains(name))
        {
            self.aliases.retain(|name| other.aliases.contains(name));
        }
        self.alias_table.merge(&other.alias_table);
        self.omz_alias_styles |= other.omz_alias_styles;
        self.styles.merge(&other.styles);
        if !self.shapes.same(&other.shapes) {
            keep_where(&mut self.shapes, |name, shape| {
                other.shape(name) == Some(shape.as_str())
            });
        }
        if !self.snapshots.same(&other.snapshots) {
            keep_where(&mut self.snapshots, |name, snapshot| {
                other.snapshots.get(name) == Some(snapshot)
            });
        }
    }

    // what each hook array may hold on one path or the other, where both know
    fn held_by_either(&self, other: &State) -> Vec<(&'static str, Option<BTreeSet<String>>)> {
        if self.vars.same(&other.vars) && self.members.same(&other.members) {
            return Vec::new();
        }
        let either = |name: &str| {
            let mut mine = self.members(name)?;
            mine.extend(other.members(name)?);
            Some(mine)
        };
        HOOK_ARRAYS
            .iter()
            .map(|name| (*name, either(name)))
            .collect()
    }

    /// The parameters either side holds that merging may change: all but
    /// those both hold with one known value, or as unknown for one reason.
    /// A name `var` does not look up in `vars` is never left out.
    fn unsettled(&self, other: &State) -> Vec<String> {
        let read_elsewhere = |name: &str| {
            name == "PATH" || name == "path" || name.bytes().all(|byte| byte.is_ascii_digit())
        };
        if self.vars.same(&other.vars) && self.causes.same(&other.causes) {
            let elsewhere = self.vars.keys().filter(|name| read_elsewhere(name));
            return elsewhere.cloned().collect();
        }
        let settled = |name: &String, mine: &Var| {
            !read_elsewhere(name)
                && other.vars.get(name) == Some(mine)
                && (*mine != Var::Unknown || self.causes.get(name) == other.causes.get(name))
        };
        let mine = self.vars.iter().filter(|(name, var)| !settled(name, var));
        let theirs = other.vars.keys();
        mine.map(|(name, _)| name)
            .chain(theirs.filter(|name| !self.vars.contains_key(*name)))
            .cloned()
            .collect()
    }

    fn merge_var(&mut self, name: &str, other: &State) {
        let (mine, theirs) = (self.var(name), other.var(name));
        if mine == theirs && mine != Var::Unknown {
            return;
        }
        let roots = |state: &State| match state.var(name) {
            Var::Unknown => state.root_causes(name),
            _ => BTreeSet::new(),
        };
        let mut joined = roots(self);
        joined.extend(roots(other));
        if joined != BTreeSet::from([name.to_string()]) {
            put(&mut self.causes, name, joined);
        }
        put(&mut self.vars, name, Var::Unknown);
    }

    // a name exported on one path only is exported for all the build knows
    fn merge_exported(&mut self, other: &State) {
        if !self.exported.names.same(&other.exported.names) {
            let mine = self
                .exported
                .iter()
                .filter(|name| !other.exported.contains(name));
            let theirs = other
                .exported
                .iter()
                .filter(|name| !self.exported.contains(name));
            let one_path: Vec<String> = mine.chain(theirs).cloned().collect();
            for name in one_path {
                self.perhaps_exported.insert(name);
            }
        }
        self.exported.merge(&other.exported);
        join(&mut self.perhaps_exported, &other.perhaps_exported);
    }

    // an attribute the paths do not agree on changes values in a way the
    // build does not know
    fn merge_attributes(&mut self, other: &State) {
        if self.attributes.same(&other.attributes) {
            return;
        }
        let differs = |(name, mine): (&String, &Attribute)| {
            (other.attributes.get(name) != Some(mine)).then(|| name.clone())
        };
        let theirs = other.attributes.keys();
        let only_theirs = theirs.filter(|name| !self.attributes.contains_key(*name));
        let differing: Vec<String> = self
            .attributes
            .iter()
            .filter_map(differs)
            .chain(only_theirs.cloned())
            .collect();
        for name in differing {
            put(&mut self.attributes, &name, Attribute::Transformed);
        }
    }

    // a function both paths define alike stays; one they define otherwise,
    // or one a path lacks, is every case either path has of it
    fn merge_functions(&mut self, other: &State) {
        let same = self.functions.same(&other.functions)
            && self.opaque.names.same(&other.opaque.names)
            && self.perhaps.same(&other.perhaps);
        if !same {
            for name in self.unlike_functions(other) {
                let cases = self.cases(&name).join(other.cases(&name));
                self.define_perhaps(&name, cases);
            }
        }
        self.opaque.any |= other.opaque.any;
    }

    // the names the two states do not hold as one function read alike, or
    // alike as one not read, or alike as one that may be
    fn unlike_functions(&self, other: &State) -> Vec<String> {
        let read = |mine: &State, theirs: &State| -> Vec<String> {
            let unlike = mine
                .functions
                .iter()
                .filter(|(name, function)| theirs.functions.get(*name) != Some(*function));
            unlike.map(|(name, _)| name.clone()).collect()
        };
        let rest = |mine: &State, theirs: &State| -> Vec<String> {
            let unread = mine
                .opaque
                .iter()
                .filter(|name| !theirs.opaque.contains(name));
            let may_be = mine
                .perhaps
                .iter()
                .filter(|(name, perhaps)| theirs.perhaps.get(*name) != Some(*perhaps));
            unread
                .chain(may_be.map(|(name, _)| name))
                .cloned()
                .collect()
        };
        let mut names = match self.functions.same(&other.functions) {
            true => Vec::new(),
            false => [read(self, other), read(other, self)].concat(),
        };
        names.extend(rest(self, other));
        names.extend(rest(other, self));
        names
    }
}

impl Frame {
    // a name one path made local, or that each saved another value for, is
    // local for the build only in part
    fn merge_locals(&mut self, other: &Frame) {
        if self.locals == other.locals && self.partly == other.partly {
            return;
        }
        let unlike = |(name, saved): (&String, &Saved)| {
            (other.locals.get(name) != Some(saved)).then(|| name.clone())
        };
        let mut partly: Vec<String> = self.locals.iter().filter_map(unlike).collect();
        for (name, saved) in &other.locals {
            if !self.locals.contains_key(name) {
                self.locals.insert(name.clone(), saved.clone());
                partly.push(name.clone());
            }
        }
        self.partly.extend(partly);
        self.partly.extend(other.partly.iter().cloned());
    }
}

impl Env for State {
    fn var(&self, name: &str) -> Var {
        if name == "PATH" || name == "path" {
            let path = self.path.as_ref();
            return path.map_or(Var::Unknown, |path| path.value(name));
        }
        if name.bytes().all(|byte| byte.is_ascii_digit()) {
            return self.positional(name);
        }
        if let Some(value) = self.vars.get(name) {
            return value.clone();
        }
        if self.forgotten {
            return Var::Unknown;
        }
        match name {
            "HOST" => return Var::Scalar(self.host.to_string()),
            "IFS" => return Var::Scalar(" \t\n\0".to_string()),
            _ => {}
        }
        if let Some(value) = self.ambient.get(name) {
            return value.clone().map_or(Var::Unset, Var::Scalar);
        }
        let shell_local = name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if shell_local && !SPECIAL.contains(&name) && !ENVIRONMENT.contains(&name) {
            Var::Unset
        } else {
            Var::Unknown
        }
    }

    fn option(&self, option: Opt) -> Option<bool> {
        self.options.get(option)
    }
}

fn strongest(current: Option<Attribute>, added: Attribute) -> Attribute {
    match (current, added) {
        (Some(Attribute::Unique) | None, added) => added,
        (Some(current), Attribute::Unique) => current,
        (Some(_), _) => Attribute::Transformed,
    }
}

fn partner(name: &str) -> Option<&'static str> {
    match name {
        "PATH" => Some("path"),
        "path" => Some("PATH"),
        _ => TIED.iter().find_map(|(upper, lower)| match name {
            _ if name == *upper => Some(*lower),
            _ if name == *lower => Some(*upper),
            _ => None,
        }),
    }
}

fn runs(dir: &str, name: &str, file: &str) -> bool {
    scanned(dir) && names(Path::new(dir), name) && is_executable(Path::new(file))
}

pub(crate) fn search_path(value: &OsStr) -> Vec<PathBuf> {
    match value.is_empty() {
        true => Vec::new(),
        false => std::env::split_paths(value).collect(),
    }
}

fn is_executable(path: &Path) -> bool {
    observe::is_executable(path)
}

fn absent(path: &Path) -> Option<bool> {
    match observe::symlink_metadata(path) {
        Ok(_) => Some(false),
        Err(error) => {
            matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory).then_some(true)
        }
    }
}

// zsh scans a directory for its table when the name is absolute with no `.` or `..` part
fn scanned(dir: &str) -> bool {
    dir.starts_with('/') && !dir.split('/').any(|part| matches!(part, "." | ".."))
}

// a directory listing gives the name as it is spelled, and never `.` or `..`
fn names(dir: &Path, name: &str) -> bool {
    observe::read_dir_matching(dir, &Pattern::escape(name))
        .is_ok_and(|entries| entries.flatten().any(|entry| entry.file_name() == name))
}

#[cfg(test)]
#[path = "../../tests/unit/eval/state_tests.rs"]
mod tests;
