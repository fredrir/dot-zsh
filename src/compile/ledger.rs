//! What startup code defines and calls, in execution order, for deferral and for code the build does not follow.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::syntax::{
    Assign, Assigned, Command, For, ForList, List, Simple, Value, Word, fingerprint,
};

use super::arguments::{Arguments, runs_command};
use super::barrier::Barrier;
use super::changes::{
    ASKED, asks, builtin_touches, declare_touches, expression_assigned, for_touches, let_touches,
    named_directories, named_reads, node_touches, redirect_touches, table_touches, text_touches,
    unknown,
};
use super::rules::Helper;
use super::{Compiler, Cx, bindkey, emulation, modules};
use crate::diag::Undeferred;
use crate::eval::alias;
use crate::eval::expand::{self, Env, Opaque, Var};
use crate::eval::options::Opt;
use crate::eval::state::{Function, Under};
use crate::exec::env;
use crate::exec::observe;
use crate::syntax::known::Known;
use crate::syntax::script;
use crate::syntax::walk::{self, option_name};

pub(super) const ANY: &str = "*";

const MATCHING: char = '\u{2}';
const LETTERS: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

// parameters every statement may go by without naming them
const AMBIENT: &[&str] = &[
    "IFS",
    "LANG",
    "LC_ALL",
    "LC_COLLATE",
    "LC_CTYPE",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NUMERIC",
    "LC_TIME",
    "PWD",
    "TZ",
];

pub(super) const COMPS: &str = "_comps";
pub(super) const COMPDEF: &str = "compdef";
// a statement that names the table compinit fills, whatever it does with it
const NAMED: &str = "_comps[]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Namespace {
    Alias,
    Bindkey,
    Completion,
    Exported,
    Function,
    Module,
    Option,
    Setting,
    Var,
    Widget,
    Zstyle,
}

impl Namespace {
    pub(super) fn name(self) -> &'static str {
        match self {
            Namespace::Alias => "alias",
            Namespace::Bindkey => "bindkey",
            Namespace::Completion => "completion",
            Namespace::Exported => "exported variable",
            Namespace::Function => "function",
            Namespace::Module => "module",
            Namespace::Option => "option",
            Namespace::Setting => "setting",
            Namespace::Var => "var",
            Namespace::Widget => "widget",
            Namespace::Zstyle => "zstyle",
        }
    }
}

impl fmt::Display for Namespace {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl Ord for Namespace {
    fn cmp(&self, other: &Self) -> Ordering {
        self.name().cmp(other.name())
    }
}

impl PartialOrd for Namespace {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Touch {
    Define,
    Call,
    Queued(usize),
    Asked(usize),
    Code(usize),
    Undone,
    Ends,
    Drain(usize),
    Rejoin(usize),
}

pub(super) type Key = (Namespace, String);

#[derive(Debug, Default, Clone)]
pub(super) struct Names {
    pub defined: BTreeSet<Key>,
    called: BTreeSet<Key>,
}

impl Names {
    // A plain name meets its own key or one that stands for many, and those sort first: the
    // rest of a unit's names, thousands for a completion section, are not walked for it.
    pub(super) fn conflict(&self, touch: Touch, key: &Key) -> Option<Undeferred> {
        if touch == Touch::Ends {
            return Some(Undeferred::EndsLater);
        }
        let (kind, name) = key;
        let plain = !wild(name) && !matches!(kind, Namespace::Zstyle | Namespace::Bindkey);
        let found = |set: &BTreeSet<Key>, covers: &dyn Fn(&str) -> bool| {
            let of_kind = set
                .range((*kind, String::new())..)
                .take_while(|own| own.0 == *kind);
            let mut early = of_kind.clone().take_while(|own| own.1.as_str() <= ANY);
            let own = match plain {
                true => early.find(|own| covers(&own.1)).or_else(|| set.get(key)),
                false => of_kind.clone().find(|own| covers(&own.1)),
            };
            own.map(|own| {
                let ambient = own.0 == Namespace::Setting;
                let (kind, name) = (kind.name(), shown(name));
                match own.1 == ANY && !ambient {
                    true => Undeferred::SetAtRuntime { kind, name },
                    false => Undeferred::ChangedLater { kind, name },
                }
            })
        };
        let styles = *kind == Namespace::Zstyle;
        let defined = |own: &str| match styles && touch == Touch::Call {
            true => own == ANY || name == ANY || style_applies(own, name),
            false => covers(*kind, own, name),
        };
        let called = |own: &str| match styles {
            true => own == ANY || name == ANY || style_applies(name, own),
            false => covers(*kind, own, name),
        };
        found(&self.defined, &defined).or_else(|| {
            (touch != Touch::Call)
                .then(|| found(&self.called, &called))
                .flatten()
        })
    }

    fn insert(&mut self, touch: Touch, key: Key) {
        match touch {
            Touch::Call => self.called.insert(key),
            _ => self.defined.insert(key),
        };
    }

    pub(super) fn touches(&self) -> impl Iterator<Item = (Touch, &Key)> {
        let defined = self.defined.iter().map(|key| (Touch::Define, key));
        defined.chain(self.called.iter().map(|key| (Touch::Call, key)))
    }

    // whether the code reads or sets a parameter that may be one of these, local where it would run
    pub(super) fn shadowed_by(&self, locals: &BTreeSet<String>) -> bool {
        let named = |key: &Key| {
            let shadowed = |local: &String| key.1 == ANY || local.eq_ignore_ascii_case(&key.1);
            key.0 == Namespace::Var && locals.iter().any(shadowed)
        };
        self.defined.iter().chain(&self.called).any(named)
    }

    // the names that are not among those the code had touched earlier
    pub(super) fn since(&self, before: &Names) -> Names {
        Names {
            defined: self.defined.difference(&before.defined).cloned().collect(),
            called: self.called.difference(&before.called).cloned().collect(),
        }
    }

    pub(super) fn defines_var(&self, name: &str) -> bool {
        self.defined.contains(&(Namespace::Var, name.to_string()))
    }

    pub(super) fn forget_read(&mut self, name: &str) {
        self.called.remove(&(Namespace::Var, name.to_string()));
    }

    // What any code may go by without naming it: how words split and sort, the time zone, the
    // directory it runs in, the settings the build keeps no account of, and whether warnings
    // of new globals are on. Queued code also goes by `zle`, which runs the queue.
    pub(super) fn go_by_ambient(&mut self) {
        let vars = AMBIENT
            .iter()
            .map(|name| (Namespace::Var, (*name).to_string()));
        let options = ["zle", "warncreateglobal", "warnnestedvar"];
        let options = options.map(|name| (Namespace::Option, name.to_string()));
        self.called.extend(vars.chain(options));
        self.called.insert((Namespace::Setting, ANY.to_string()));
    }

    // what the code sets that all later code may go by
    pub(super) fn sets_ambient(&self) -> Option<&Key> {
        self.defined.iter().find(|(kind, name)| match kind {
            Namespace::Setting => name != ANY,
            Namespace::Var => AMBIENT.contains(&name.as_str()),
            _ => false,
        })
    }

    pub(super) fn options_set(&self) -> impl Iterator<Item = &str> {
        let options = self.defined.iter().filter(|key| key.0 == Namespace::Option);
        options.map(|key| key.1.as_str())
    }

    pub(super) fn defines(&self, kind: Namespace, name: &str) -> bool {
        self.defined.contains(&(kind, name.to_string()))
    }

    pub(super) fn reads(&self, kind: Namespace, name: &str) -> bool {
        self.called.contains(&(kind, name.to_string()))
    }
}

// whose parameters code reads: the statement's own, a subshell's copy of them, or a called function's
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Here,
    Forked,
    Called,
}

#[derive(Debug, Clone, Default)]
struct Body {
    names: Names,
    locals: BTreeSet<String>,
    anonymous: Vec<Body>,
    subshells: Vec<Body>,
    functions: BTreeMap<String, Body>,
    lists: Rc<[List]>,
}

#[derive(Debug)]
pub(super) struct Unit {
    pub head: String,
    pub tail: String,
    pub place: PathBuf,
    pub window: bool,
    pub names: Names,
    pub after: usize,
    pub parts: Vec<(usize, Names)>,
    pub compinit: bool,
    pub compdefs: bool,
}

#[derive(Debug, Default)]
pub(super) struct Ledger {
    collecting: Option<Names>,
    collected: usize,
    pub events: Vec<(Touch, Key)>,
    pub units: Vec<Unit>,
    bodies: BTreeMap<String, Body>,
    replaced: Vec<(String, Option<Body>)>,
    snapshots: BTreeMap<String, OptionMark>,
    pub compinit: Option<usize>,
    pub spoiled: Option<Undeferred>,
    code: Vec<Code>,
    pub barriers: Vec<Barrier>,
    pub drains: usize,
    pub senses: BTreeMap<usize, bool>,
}

// code the startup files queue with `defer`, which runs once startup is over
#[derive(Debug)]
enum Code {
    Unread,
    Read(Body),
    Compiled(Names),
}

pub(super) struct Mark {
    len: (usize, usize, usize),
    collecting: Option<Names>,
    barriers: usize,
}

// what a stretch of code recorded, and where it began
#[derive(Debug)]
pub(super) struct Recorded {
    events: Vec<(Touch, Key)>,
    names: Names,
}

impl Recorded {
    /// The names the stretch set, whatever it set them to.
    pub(super) fn set(&self) -> BTreeSet<Key> {
        let sets = |touch: &Touch| matches!(touch, Touch::Define | Touch::Queued(_));
        let events = self.events.iter().filter(|(touch, _)| sets(touch));
        events.map(|(_, key)| key.clone()).collect()
    }
}

pub(super) struct Began {
    events: usize,
    names: Option<Names>,
}

// where option changes began that a function's local options or a snapshot may undo
#[derive(Debug, Clone)]
pub(super) struct OptionMark {
    events: usize,
    units: usize,
    collected: usize,
    defined: BTreeSet<Key>,
}

impl Ledger {
    pub(super) fn mark(&self) -> Mark {
        Mark {
            len: self.len(),
            collecting: self.collecting.clone(),
            barriers: self.barriers.len(),
        }
    }

    pub(super) fn reset(&mut self, mark: Mark) {
        self.truncate(mark.len);
        self.collecting = mark.collecting;
        self.barriers.truncate(mark.barriers);
    }

    pub(super) fn collecting(&self) -> Option<&Names> {
        self.collecting.as_ref()
    }

    pub(super) fn len(&self) -> (usize, usize, usize) {
        (self.events.len(), self.units.len(), self.replaced.len())
    }

    pub(super) fn begin(&self) -> Began {
        Began {
            events: self.events.len(),
            names: self.collecting.clone(),
        }
    }

    pub(super) fn recorded_since(&self, began: &Began) -> Recorded {
        let before = began.names.as_ref();
        let added = |now: &BTreeSet<Key>, before: Option<&BTreeSet<Key>>| {
            now.iter()
                .filter(|key| !before.is_some_and(|before| before.contains(*key)))
                .cloned()
                .collect()
        };
        let names = self.collecting.as_ref().map(|names| Names {
            defined: added(&names.defined, before.map(|names| &names.defined)),
            called: added(&names.called, before.map(|names| &names.called)),
        });
        Recorded {
            events: self.events[began.events.min(self.events.len())..].to_vec(),
            names: names.unwrap_or_default(),
        }
    }

    // an assignment in front of a command holds for the command only: no later code meets it
    pub(super) fn forget_since(&mut self, began: Began) {
        self.events.truncate(began.events);
        self.senses.split_off(&began.events);
        if let (Some(names), Some(before)) = (&mut self.collecting, began.names) {
            *names = before;
        }
    }

    // what ran since `began` is known more closely than it was recorded
    pub(super) fn record_instead(&mut self, began: Began, recorded: Recorded) {
        self.events.truncate(began.events);
        self.senses.split_off(&began.events);
        self.events.extend(recorded.events);
        self.snapshots.retain(|_, mark| mark.events <= began.events);
        if let (Some(names), Some(before)) = (&mut self.collecting, began.names) {
            *names = before;
            names.defined.extend(recorded.names.defined);
            names.called.extend(recorded.names.called);
        }
    }

    pub(super) fn option_mark(&self) -> OptionMark {
        let defined = self.collecting.iter().flat_map(|names| &names.defined);
        OptionMark {
            events: self.events.len(),
            units: self.units.len(),
            collected: self.collected,
            defined: defined
                .filter(|key| key.0 == Namespace::Option)
                .cloned()
                .collect(),
        }
    }

    pub(super) fn mark_snapshot(&mut self, name: &str) {
        self.snapshots.insert(name.to_string(), self.option_mark());
    }

    pub(super) fn undo_snapshot(&mut self, name: &str) -> bool {
        match self.snapshots.get(name).cloned() {
            Some(mark) => self.undo_options(&mark),
            None => false,
        }
    }

    // no unit began since the mark, so none runs with the options changed since
    pub(super) fn undo_options(&mut self, mark: &OptionMark) -> bool {
        if mark.units != self.units.len() || mark.collected != self.collected {
            return false;
        }
        for (touch, key) in self.events.iter_mut().skip(mark.events) {
            if *touch == Touch::Define && key.0 == Namespace::Option {
                *touch = Touch::Undone;
            }
        }
        if let Some(names) = &mut self.collecting {
            names
                .defined
                .retain(|key| key.0 != Namespace::Option || mark.defined.contains(key));
        }
        true
    }

    pub(super) fn truncate(&mut self, (events, units, replaced): (usize, usize, usize)) {
        self.events.truncate(events);
        self.senses.split_off(&events);
        self.units.truncate(units);
        self.snapshots.retain(|_, mark| mark.events <= events);
        self.compinit = self.compinit.filter(|unit| *unit < units);
        while self.replaced.len() > replaced {
            let Some((name, body)) = self.replaced.pop() else {
                break;
            };
            match body {
                Some(body) => self.bodies.insert(name, body),
                None => self.bodies.remove(&name),
            };
        }
    }

    fn set_body(&mut self, name: &str, body: Option<Body>) {
        let previous = match body {
            Some(body) => self.bodies.insert(name.to_string(), body),
            None => self.bodies.remove(name),
        };
        self.replaced.push((name.to_string(), previous));
    }

    pub(super) fn defined(&self) -> impl Iterator<Item = &Key> {
        let reads = |touch: &Touch| {
            let marks = matches!(touch, Touch::Drain(_) | Touch::Rejoin(_));
            marks || matches!(touch, Touch::Call | Touch::Asked(_))
        };
        let events = self.events.iter().filter(move |(touch, _)| !reads(touch));
        events.map(|(_, key)| key)
    }

    pub(super) fn has_body(&self, name: &str) -> bool {
        self.bodies.contains_key(name)
    }

    pub(super) fn forget_bodies(&mut self) {
        let names: Vec<String> = self.bodies.keys().cloned().collect();
        for name in names {
            self.set_body(&name, None);
        }
    }

    // where a deferred compinit stood, the bundle reads `fpath` for it and defines a `compdef`
    // that queues: code queued before that place would meet both where the sources have neither
    // whether `warn_create_global` may be on where the next unit stands: set, or set by a name
    // the build cannot tell, and not put back off since
    pub(super) fn warns_of_globals(&self) -> bool {
        let named = |name: &str| name == "warncreateglobal" || name == ANY;
        let sets = |(_, (touch, (kind, name))): &(usize, &(Touch, Key))| {
            *touch == Touch::Define && *kind == Namespace::Option && named(name)
        };
        let last = self.events.iter().enumerate().rev().find(sets);
        last.is_some_and(|(at, (_, (_, name)))| name == ANY || self.senses.get(&at) != Some(&false))
    }

    pub(super) fn stand_in(&mut self) {
        let read = (Touch::Call, (Namespace::Var, "fpath".to_string()));
        let stub = (Touch::Define, (Namespace::Function, COMPDEF.to_string()));
        self.events.extend([read, stub]);
    }

    // a deferred completion setup leaves a compdef that queues in its place, so the name is defined either way
    fn stands_in(&mut self, key: &Key) -> bool {
        let stand_in = *key == (Namespace::Function, COMPDEF.to_string());
        match self
            .compinit
            .filter(|_| stand_in && self.collecting.is_none())
        {
            Some(unit) => {
                self.events.push((Touch::Asked(unit), key.clone()));
                true
            }
            None => false,
        }
    }

    // moves what a completion script sets to the compinit unit, unless code
    // since that unit set, called, or read one of the names
    pub(super) fn bind_at_compinit(&mut self, keys: BTreeSet<Key>) -> bool {
        let Some((index, unit)) = self
            .compinit
            .and_then(|index| Some((index, self.units.get(index)?)))
        else {
            return false;
        };
        let binds = Names {
            defined: keys,
            called: BTreeSet::new(),
        };
        let touched = |(touch, key): (Touch, &Key)| match touch {
            Touch::Queued(_) => binds.conflict(Touch::Define, key).is_some(),
            Touch::Define | Touch::Call | Touch::Ends => binds.conflict(touch, key).is_some(),
            Touch::Asked(_)
            | Touch::Code(_)
            | Touch::Undone
            | Touch::Drain(_)
            | Touch::Rejoin(_) => false,
        };
        let since = self.events[unit.after.min(self.events.len())..]
            .iter()
            .map(|(touch, key)| (*touch, key));
        let later = self.units[index + 1..]
            .iter()
            .flat_map(|unit| unit.names.touches());
        let collecting = self.collecting.iter().flat_map(Names::touches);
        let own = binds
            .defined
            .iter()
            .any(|key| unit.names.defined.contains(key));
        if own || since.chain(later).chain(collecting).any(touched) {
            return false;
        }
        self.units[index].names.defined.extend(binds.defined);
        true
    }

    fn event(&mut self, touch: Touch, key: Key) {
        let touch = match (touch, key.0, self.compinit) {
            (Touch::Define, Namespace::Completion, Some(unit)) => Touch::Queued(unit),
            _ => touch,
        };
        self.events.push((touch, key));
    }

    fn running(
        &self,
        body: &Body,
        scope: Scope,
        opaque: &dyn Fn(&str, bool) -> bool,
    ) -> (Vec<(Touch, Key)>, BTreeMap<String, Body>) {
        let (own, forked) = (scope != Scope::Called, scope == Scope::Forked);
        let mut seen = BTreeSet::new();
        let mut defined: BTreeMap<&str, &Body> = BTreeMap::new();
        let mut kept: BTreeSet<&str> = BTreeSet::new();
        let mut pending = vec![(body, BTreeSet::new(), forked, own)];
        let mut out = Vec::new();
        while let Some((body, locals, forked, own)) = pending.pop() {
            for (name, body) in &body.functions {
                defined.insert(name.as_str(), body);
                if !forked {
                    kept.insert(name.as_str());
                }
            }
            let inner: BTreeSet<String> = locals.union(&body.locals).cloned().collect();
            pending.extend(
                body.anonymous
                    .iter()
                    .map(|body| (body, inner.clone(), forked, false)),
            );
            pending.extend(
                body.subshells
                    .iter()
                    .map(|body| (body, inner.clone(), true, own)),
            );
            let mut touches = Vec::new();
            for (touch, key) in body.names.touches() {
                match (touch, key) {
                    (_, (Namespace::Var, var)) if locals.contains(var) => continue,
                    (Touch::Call, (Namespace::Function, callee)) => {
                        let nested = defined.get(callee.as_str()).copied();
                        let called = nested.or_else(|| self.bodies.get(callee));
                        let shipped = called.is_none() && SHIPPED.contains(&callee.as_str());
                        if shipped {
                        } else if nested.is_none()
                            && (callee == ANY || opaque(callee, called.is_some()))
                        {
                            touches.extend(unknown());
                        } else if let Some(called) = called {
                            if seen.insert((callee, inner.clone(), forked)) {
                                pending.push((called, inner.clone(), forked, false));
                            }
                        } else {
                            touches.extend(started(callee));
                        }
                    }
                    _ => {}
                }
                touches.push((touch, key.clone()));
            }
            if !own {
                for (_, key) in &mut touches {
                    unscope(key);
                }
            }
            match forked {
                true => out.extend(reads(touches)),
                false => out.extend(touches),
            }
        }
        let defined = defined
            .into_iter()
            .filter(|(name, _)| kept.contains(name))
            .map(|(name, body)| (name.to_string(), body.clone()))
            .collect();
        (out, defined)
    }
}

impl Compiler {
    pub(super) fn collect_unit<R>(
        &mut self,
        cx: &Cx,
        run: impl FnOnce(&mut Self, &Cx) -> R,
    ) -> (R, Names) {
        let outer = self.progress.ledger.collecting.replace(Names::default());
        self.progress.ledger.spoiled = None;
        self.progress.ledger.collected += 1;
        let result = run(self, &cx.suspend_deferral());
        let names =
            std::mem::replace(&mut self.progress.ledger.collecting, outer).unwrap_or_default();
        self.progress.ledger.collected += 1;
        (result, names)
    }

    // a unit queued after this code runs after it, where the sources run the unit first
    pub(super) fn record_queued(&mut self, args: &[Word]) -> Option<usize> {
        if self.progress.ledger.collecting.is_some() {
            return None;
        }
        let state = &self.progress.state;
        let values: Option<Vec<String>> = args.iter().map(|arg| expand::arg(arg, state)).collect();
        let program = values.and_then(|values| script::parse(&values.join(" ")).ok());
        let code = program.map_or(Code::Unread, |program| {
            Code::Read(read_body(&program.lists, false))
        });
        let ledger = &mut self.progress.ledger;
        ledger.code.push(code);
        let index = ledger.code.len() - 1;
        ledger
            .events
            .push((Touch::Code(index), (Namespace::Var, ANY.to_string())));
        Some(index)
    }

    pub(super) fn compiled_queued(&mut self, code: Option<usize>, names: Option<Names>) {
        if let Some(code) = code.and_then(|index| self.progress.ledger.code.get_mut(index)) {
            *code = names.map_or(Code::Unread, Code::Compiled);
        }
    }

    pub(super) fn queued_touches(&self, index: usize) -> Vec<(Touch, Key)> {
        let state = &self.progress.state;
        let opaque = |name: &str, read: bool| state.opaque(name, read);
        match self.progress.ledger.code.get(index) {
            None | Some(Code::Unread) => unknown(),
            Some(Code::Read(body)) => {
                let touches = self.progress.ledger.running(body, Scope::Called, &opaque).0;
                let keyed = |(touch, key)| {
                    self.keys(touch, key)
                        .into_iter()
                        .map(move |key| (touch, key))
                };
                touches.into_iter().flat_map(keyed).collect()
            }
            Some(Code::Compiled(names)) => names
                .touches()
                .map(|(touch, key)| (touch, key.clone()))
                .collect(),
        }
    }

    pub(super) fn record_in_place(&mut self, names: &Names) {
        for (touch, key) in names.touches() {
            self.progress.ledger.event(touch, key.clone());
        }
    }

    pub(super) fn touch(&mut self, touch: Touch, key: Key) {
        self.touch_with(touch, key, false);
    }

    fn touch_with(&mut self, touch: Touch, key: Key, aliases_applied: bool) -> Vec<(Touch, Key)> {
        let (touches, functions) = match (touch, &key) {
            (Touch::Call, (Namespace::Function, name)) => {
                let state = &self.progress.state;
                let opaque = |name: &str, read: bool| state.opaque(name, read);
                match self.progress.ledger.bodies.get(name) {
                    _ if name == ANY => (unknown(), BTreeMap::new()),
                    Some(body) if !opaque(name, true) => {
                        self.progress.ledger.running(body, Scope::Called, &opaque)
                    }
                    None if SHIPPED.contains(&name.as_str()) => (Vec::new(), BTreeMap::new()),
                    called if opaque(name, called.is_some()) => (unknown(), BTreeMap::new()),
                    _ => (started(name), BTreeMap::new()),
                }
            }
            _ => (Vec::new(), BTreeMap::new()),
        };
        let assigned = key.0 == Namespace::Var;
        let touches: Vec<(Touch, Key)> = std::iter::once((touch, key)).chain(touches).collect();
        self.alias_touches(&touches[usize::from(!assigned)..], aliases_applied);
        let defined = self.defined(&functions);
        self.record(touches.clone());
        self.define_bodies(functions, &defined);
        touches
    }

    fn defined(&self, functions: &BTreeMap<String, Body>) -> BTreeSet<String> {
        let state = &self.progress.state;
        functions
            .keys()
            .filter(|name| {
                self.progress.ledger.bodies.contains_key(*name)
                    || state.functions.contains_key(*name)
                    || state.opaque(name, false)
            })
            .cloned()
            .collect()
    }

    fn define_bodies(&mut self, functions: BTreeMap<String, Body>, defined: &BTreeSet<String>) {
        let under = self.defines_under();
        for (name, body) in functions {
            match defined.contains(&name) {
                true => self.progress.state.define_opaque(&name),
                false => self
                    .progress
                    .state
                    .define_function(&name, defined_by(&body.lists, under.clone())),
            }
            self.progress.ledger.set_body(&name, Some(body));
        }
    }

    fn resolve_arithmetic_values(&self, touches: Vec<(Touch, Key)>) -> Vec<(Touch, Key)> {
        let mut out = Vec::new();
        for (touch, (kind, name)) in touches {
            let Some(param) = name.strip_prefix('$').filter(|_| kind == Namespace::Var) else {
                out.push((touch, (kind, name)));
                continue;
            };
            let value = match self.progress.state.var(param) {
                _ if param == ANY => None,
                Var::Unset => Some(String::new()),
                Var::Scalar(value) => Some(value),
                Var::Array(values) => Some(values.join(" ")),
                Var::Unknown => self
                    .progress
                    .state
                    .shape(param)
                    .map(|shape| shape.replace('\u{1}', "1")),
            };
            let names = match value {
                Some(value)
                    if value.contains('=') || value.contains("++") || value.contains("--") =>
                {
                    expression_assigned(&value)
                }
                Some(_) | None => Vec::new(),
            };
            out.extend(names.iter().map(|name| (Touch::Define, assigned(name))));
        }
        out
    }

    fn record(&mut self, touches: Vec<(Touch, Key)>) {
        for (touch, key) in touches {
            let asked = touch == Touch::Call && key.0 == Namespace::Var && key.1.starts_with(ASKED);
            let keys = self.keys(touch, key);
            let Some(key) = keys.last() else {
                continue;
            };
            if asked && self.progress.ledger.stands_in(key) {
                continue;
            }
            if (touch, key.0) == (Touch::Define, Namespace::Function)
                && self.progress.ledger.bodies.contains_key(&key.1)
            {
                self.progress.ledger.set_body(&key.1.clone(), None);
            }
            for key in keys {
                self.note(touch, key);
            }
        }
    }

    // the names a touch is recorded under, its own last
    fn keys(&self, touch: Touch, key: Key) -> Vec<Key> {
        let state = &self.progress.state;
        if (touch, key.0) == (Touch::Call, Namespace::Alias) {
            let turn = state.alias_table.named_in_turn(&key.1);
            let turn = turn.unwrap_or_else(|| vec![ANY.to_string()]);
            let turn = turn.into_iter().map(|name| (Namespace::Alias, name));
            return turn.chain([key]).collect();
        }
        if key.0 != Namespace::Var {
            return vec![key];
        }
        if key.1.starts_with('$')
            || state.is_local(&key.1)
            || (key.1 == "0" && self.zero_is_scoped())
        {
            return Vec::new();
        }
        if touch == Touch::Call {
            let name = key.1.trim_start_matches(ASKED);
            let bound = bound_read(name, state);
            return bound.into_iter().chain([read(name, state)]).collect();
        }
        let name = tied(&key.1).unwrap_or(&key.1).to_string();
        let exported = touch == Touch::Define && self.may_export(&name);
        let exported = exported.then(|| (Namespace::Exported, name.clone()));
        let described: &[&str] = match name.as_str() {
            "TERM" => &["terminfo", "termcap"],
            _ => &[],
        };
        let described = described
            .iter()
            .map(|table| (Namespace::Var, (*table).to_string()));
        exported
            .into_iter()
            .chain(described)
            .chain([(Namespace::Var, name)])
            .collect()
    }

    fn note(&mut self, touch: Touch, key: Key) {
        match &mut self.progress.ledger.collecting {
            Some(names) if touch == Touch::Call => {
                names.called.insert(key);
            }
            Some(names) => {
                names.defined.insert(key);
            }
            None => self.progress.ledger.event(touch, key),
        }
    }

    // commands see what the compiled code exported and what a login passes down, as when the build runs one
    fn may_export(&self, name: &str) -> bool {
        let state = &self.progress.state;
        wild(name)
            || name == "path"
            || env::login(name)
            || env::terminal(name)
            || env::session(name)
            || !state.exports_known()
            || state.option(Opt::AllExport) != Some(false)
            || state.exported().any(|exported| exported == name)
    }

    pub(super) fn record_export(&mut self, name: &str) {
        self.touch(Touch::Define, (Namespace::Exported, name.to_string()));
    }

    // with `function_argzero`, `$0` belongs to the file or function that is running
    fn zero_is_scoped(&self) -> bool {
        let state = &self.progress.state;
        state.option(Opt::FunctionArgZero) == Some(true)
            && (state.in_function() || state.var("0") != Var::Unknown)
    }

    pub(super) fn record_function(&mut self, name: &str, body: &[List]) {
        self.touch(Touch::Define, (Namespace::Function, name.to_string()));
        self.progress
            .ledger
            .set_body(name, Some(function_body(body, &mut Vec::new())));
    }

    pub(super) fn record_assign(&mut self, name: &str, local: bool) {
        if !local && !self.progress.state.is_local(name) {
            self.touch(Touch::Define, assigned(name));
        }
    }

    pub(super) fn record_assignment(&mut self, assign: &Assign, local: bool) -> Vec<(Touch, Key)> {
        let key = assigned_in(assign.name.text(), &self.progress.state);
        if local || self.progress.state.is_local(assign.name.text()) {
            return vec![(Touch::Define, key)];
        }
        let touches = self.touch_with(Touch::Define, key, false);
        self.alias_touches(&touches, false);
        touches
    }

    pub(super) fn record_unfollowed(&mut self, lists: &[List]) -> Vec<(Touch, Key)> {
        let body = read_body(lists, self.progress.state.in_function());
        self.record_body(&body, Scope::Here)
    }

    // a test the build decides, like code a subshell runs, changes nothing but reads all it names
    pub(super) fn record_reads(&mut self, lists: &[List]) {
        let body = read_body(lists, self.progress.state.in_function());
        let state = &self.progress.state;
        let opaque = |name: &str, read: bool| state.opaque(name, read);
        let (reads, _) = self.progress.ledger.running(&body, Scope::Forked, &opaque);
        self.record(reads);
    }

    fn record_forked(&mut self, lists: &[List]) {
        for forked in walk::forked(lists) {
            self.record_reads(forked);
        }
    }

    pub(super) fn record_test(&mut self, command: &Command) {
        let list = List::of(command.clone());
        self.record_reads(std::slice::from_ref(&list));
    }

    pub(super) fn record_end(&mut self) {
        if self.progress.ledger.collecting.is_none() {
            let key = (Namespace::Var, ANY.to_string());
            self.progress.ledger.event(Touch::Ends, key);
        }
    }

    pub(super) fn record_call(&mut self, name: &str) -> Vec<(Touch, Key)> {
        let mut touches = vec![(Touch::Call, (Namespace::Function, name.to_string()))];
        let helper = Helper::parse(name).filter(|helper| self.helper_matches(*helper));
        touches.extend(helper.into_iter().flat_map(helper_touches));
        self.record(touches.clone());
        touches
    }

    pub(super) fn record_node(&mut self, command: &Command) -> Vec<(Touch, Key)> {
        self.record_forked(std::slice::from_ref(&List::of(command.clone())));
        let touches = self.resolve_arithmetic_values(node_touches(command));
        self.alias_touches(&touches, false);
        self.record(touches.clone());
        touches
    }

    pub(super) fn record_unknown(&mut self) -> Vec<(Touch, Key)> {
        let touches = unknown();
        self.alias_touches(&touches, false);
        self.record(touches.clone());
        touches
    }

    pub(super) fn record_loop(&mut self, node: &For) -> Vec<(Touch, Key)> {
        for name in loop_assigned(node) {
            self.record_assign(&name, false);
        }
        for word in walk::for_words(&node.list).into_iter().flatten() {
            self.record_substituted(word);
        }
        let touches = self.resolve_arithmetic_values(for_touches(node));
        self.alias_touches(&touches, false);
        self.record(touches.clone());
        touches
    }

    fn record_substituted(&mut self, word: &Word) {
        let expansions = word.expansions();
        let substituted = expansions.substitutions.iter().map(|found| &found.body);
        let mut forked = false;
        for program in substituted.chain(&expansions.processes) {
            self.record_reads(&program.lists);
            forked = true;
        }
        match written_process(word) {
            Some(Ok(program)) => {
                self.record_reads(&program.lists);
                forked = true;
            }
            Some(Err(())) => drop(self.record_unknown()),
            None => {}
        }
        if forked {
            self.record(alias_reads(word.text()));
        }
    }

    pub(super) fn record_expansions(&mut self, simple: &Simple) -> Vec<(Touch, Key)> {
        let state = &self.progress.state;
        let alone = simple.assigns.len() <= 1;
        let read = |word: &Word, scalar: bool| alone.then(|| read_by(word, scalar, state))?;
        let touches = expansion_touches(simple, &read);
        for (word, _) in expanded(simple) {
            self.record_substituted(word);
        }
        let mut out = Vec::new();
        for (touch, key) in self.resolve_arithmetic_values(touches) {
            out.extend(self.touch_with(touch, key, false));
        }
        out
    }

    pub(super) fn record_command(
        &mut self,
        name: &str,
        args: &[Word],
        aliases_applied: bool,
    ) -> Vec<(Touch, Key)> {
        if let Some(helper) = Helper::parse(name).filter(|helper| self.helper_matches(*helper)) {
            self.record(helper_touches(helper));
            return Vec::new();
        }
        if options_hidden(name, args, &self.progress.state) {
            return self.record_unknown();
        }
        let aliased = Known::parse(name) == Some(Known::Alias);
        let values: Vec<String> = args
            .iter()
            .flat_map(|arg| {
                expand::words(arg, &self.progress.state)
                    .or_else(|| {
                        self.alias_named(arg)
                            .filter(|_| aliased)
                            .map(|name| vec![name])
                    })
                    .unwrap_or_else(|| vec![arg.text().to_string()])
            })
            .collect();
        let code = match Known::parse(name) {
            Some(command) if command.declares() => {
                self.record(named_reads(name, &values));
                return Vec::new();
            }
            Some(Known::Trap) if self.exit_trap(args) => return Vec::new(),
            // the code `emulate` runs is followed where the command is, like the text of an `eval`
            Some(Known::Emulate)
                if emulation::code(&self.values(args)).is_some()
                    && !self.progress.state.opaque(name, false) =>
            {
                return Vec::new();
            }
            Some(command @ (Known::Trap | Known::Emulate)) => {
                if command == Known::Trap {
                    self.record(table_touches(command, &values, ""));
                }
                let in_function = self.progress.state.in_function();
                code_run_in_shell(
                    name,
                    args,
                    &self.progress.state,
                    in_function,
                    &mut Vec::new(),
                )
            }
            _ => None,
        };
        match code {
            Some(ShellCode::Read(body)) => self.record_body(&body, Scope::Called),
            Some(ShellCode::Unknown) => self.record_unknown(),
            None => {
                let began = self.progress.ledger.events.len();
                let mut out = Vec::new();
                for (touch, key) in command_touches(name, &values) {
                    out.extend(self.touch_with(touch, key, aliases_applied));
                }
                self.options_sensed(name, args, began);
                out
            }
        }
    }

    // `alias NAME=VALUE` sets NAME whatever VALUE turns out to be
    fn alias_named(&self, operand: &Word) -> Option<String> {
        let (name, _) = operand.split_at_equals()?;
        let name = expand::arg(&name, &self.progress.state)?;
        Some(format!("{name}="))
    }

    fn record_body(&mut self, body: &Body, scope: Scope) -> Vec<(Touch, Key)> {
        let state = &self.progress.state;
        let opaque = |name: &str, read: bool| state.opaque(name, read);
        let (touches, functions) = self.progress.ledger.running(body, scope, &opaque);
        let touches = self.resolve_arithmetic_values(touches);
        self.alias_touches(&touches, false);
        let defined = self.defined(&functions);
        self.record(touches.clone());
        self.define_bodies(functions, &defined);
        touches
    }

    pub(super) fn define_text(&mut self, name: &str, text: &str) {
        let Ok(program) = script::parse(text) else {
            return;
        };
        let body = function_body(&program.lists, &mut Vec::new());
        let function = defined_by(&body.lists, self.defines_under());
        self.progress.state.define_function(name, function);
        self.progress.ledger.set_body(name, Some(body));
    }
}

impl Compiler {
    pub(super) fn reads_set_style(&self, lists: &[List]) -> bool {
        let reads = style_reads(lists, &self.progress.state);
        if reads.is_empty() {
            return false;
        }
        let ledger = &self.progress.ledger;
        let defined: Vec<&String> = ledger
            .events
            .iter()
            .filter(|(touch, _)| *touch != Touch::Call)
            .map(|(_, key)| key)
            .chain(ledger.units.iter().flat_map(|unit| &unit.names.defined))
            .chain(ledger.collecting.iter().flat_map(|names| &names.defined))
            .filter(|(kind, _)| *kind == Namespace::Zstyle)
            .map(|(_, name)| name)
            .collect();
        reads.iter().any(|read| {
            read == ANY
                || defined
                    .iter()
                    .any(|name| *name == ANY || style_applies(name, read))
        })
    }
}

fn style_reads(lists: &[List], state: &crate::eval::state::State) -> Vec<String> {
    walk::commands(lists)
        .into_iter()
        .flat_map(|(_, command)| match command {
            Command::Simple(simple) => {
                let words = &simple.words;
                match walk::invoked(words).split_first() {
                    Some((name, args)) if walk::named(name.text()) == Some(Known::Zstyle) => {
                        let values: Vec<String> = args
                            .iter()
                            .map(|arg| expand::arg(arg, state).unwrap_or_else(|| ANY.to_string()))
                            .collect();
                        zstyle_touches(&values)
                            .into_iter()
                            .filter(|(touch, _)| *touch == Touch::Call)
                            .map(|(_, (_, name))| name)
                            .collect()
                    }
                    _ => Vec::new(),
                }
            }
            Command::Function(node) if node.is_anonymous() => style_reads(&node.body.lists, state),
            _ => Vec::new(),
        })
        .collect()
}

fn command_touches(name: &str, values: &[String]) -> Vec<(Touch, Key)> {
    let mut touches = named_reads(name, values);
    touches.extend(changes(name, values));
    touches
}

// `command` and `exec` start a command or ask about one; the other prefixes run what follows them
fn prefixed(name: &str, values: &[String]) -> Option<Vec<(Touch, Key)>> {
    match name {
        "command" if asks(values) => Some(Vec::new()),
        "command" | "exec" => {
            let run = values.iter().find(|value| !value.starts_with('-'));
            Some(run.map(|name| external(name)).unwrap_or_default())
        }
        name if walk::modifier(name) => Some(
            values
                .split_first()
                .map(|(name, rest)| command_touches(name, rest))
                .unwrap_or_default(),
        ),
        _ => None,
    }
}

fn changes(name: &str, values: &[String]) -> Vec<(Touch, Key)> {
    if let Some(touches) = prefixed(name, values) {
        return touches;
    }
    let flags: String = values
        .iter()
        .filter(|value| value.starts_with('-'))
        .flat_map(|value| value.chars().skip(1))
        .collect();
    let operands = values
        .iter()
        .map(String::as_str)
        .filter(|value| !value.starts_with(['-', '+']));
    let define = |kind: Namespace, name: &str| (Touch::Define, (kind, static_name(name)));
    let assign = |name: &str| (Touch::Define, assigned(name));
    match Known::parse(name) {
        Some(Known::Alias) => operands
            .filter_map(|operand| operand.split_once('=').map(|(name, _)| name))
            .map(|alias| define(Namespace::Alias, alias))
            .collect(),
        Some(Known::Unalias) if flags.contains('a') => vec![define(Namespace::Alias, ANY)],
        Some(Known::Unalias) if flags.contains('m') => operands
            .map(|pattern| (Touch::Define, (Namespace::Alias, matching(pattern))))
            .collect(),
        Some(Known::Unalias) => operands
            .map(|alias| define(Namespace::Alias, alias))
            .collect(),
        Some(Known::Read) => read_targets(values)
            .iter()
            .map(|name| assign(name))
            .collect(),
        Some(Known::Print) => option_arguments(values, "CfuvxX", 'v')
            .map(assign)
            .collect(),
        Some(Known::Printf) => option_arguments(values, "v", 'v')
            .map(assign)
            .chain(printf_reads(values))
            .collect(),
        Some(Known::Getopts) => values
            .get(1)
            .map(String::as_str)
            .into_iter()
            .chain(["OPTARG", "OPTIND"])
            .map(assign)
            .collect(),
        Some(Known::Let) => values.iter().flat_map(|value| let_touches(value)).collect(),
        Some(Known::Zparseopts) => zparseopts_targets(values)
            .iter()
            .map(|name| assign(name))
            .collect(),
        Some(
            command @ (Known::Unfunction
            | Known::Unset
            | Known::Setopt
            | Known::Unsetopt
            | Known::Set
            | Known::Emulate
            | Known::Autoload
            | Known::Disable
            | Known::Enable
            | Known::Compinit
            | Known::Source
            | Known::Eval
            | Known::Trap),
        ) => table_touches(command, values, &flags),
        Some(command) if command.declares() => declare_touches(values),
        Some(Known::Zstyle) => zstyle_touches(values),
        Some(Known::Zle) => zle_touches(values),
        Some(Known::Compdef) if !flags.contains(['k', 'K', 'p', 'P', 'e']) => values
            .iter()
            .filter(|value| !value.starts_with('-'))
            .skip(usize::from(!flags.contains('d')))
            .map(|command| {
                define(
                    Namespace::Completion,
                    command.split('=').next().unwrap_or(command),
                )
            })
            .collect(),
        Some(Known::AddZshHook) => operands
            .take(1)
            .flat_map(|hook| {
                let hooks = format!("{hook}_functions");
                [
                    (Touch::Call, (Namespace::Var, static_name(&hooks))),
                    define(Namespace::Var, &hooks),
                ]
            })
            .chain([shipped_call(name)])
            .collect(),
        Some(Known::Bindkey) => bindkey::touches(values),
        _ if static_name(name) == ANY => unknown(),
        _ => builtin_touches(name, values, &flags)
            .unwrap_or_else(|| vec![(Touch::Call, (Namespace::Function, name.to_string()))]),
    }
}

// a call of a function zsh ships needs the function there, as an `autoload` leaves it
fn shipped_call(name: &str) -> (Touch, Key) {
    (Touch::Call, (Namespace::Function, name.to_string()))
}

// `zle -N`, `-C` and `-D` set a widget; `-A OLD NEW` reads one and sets the other
fn zle_touches(values: &[String]) -> Vec<(Touch, Key)> {
    let widget = |touch, name: &String| (touch, (Namespace::Widget, static_name(name)));
    match (
        values.first().map(String::as_str),
        values.get(1),
        values.get(2),
    ) {
        (Some("-N" | "-C" | "-D"), Some(new), _) => vec![widget(Touch::Define, new)],
        (Some("-A"), Some(old), Some(new)) => {
            vec![widget(Touch::Call, old), widget(Touch::Define, new)]
        }
        _ => Vec::new(),
    }
}

// what a call of one of the build's helpers reads and sets: the lists they add to, and the
// search path a command is looked up on
fn helper_touches(helper: Helper) -> Vec<(Touch, Key)> {
    let var = |name: &str| (Namespace::Var, name.to_string());
    let lists = helper.assigns().iter();
    let mut out: Vec<(Touch, Key)> = lists
        .flat_map(|name| [(Touch::Call, var(name)), (Touch::Define, var(name))])
        .collect();
    if matches!(
        helper,
        Helper::HasCmd | Helper::CachedEval | Helper::AddPlugins
    ) {
        out.push((Touch::Call, var("path")));
    }
    out
}

fn zstyle_touches(values: &[String]) -> Vec<(Touch, Key)> {
    let style = |touch, pair: &[String]| (touch, (Namespace::Zstyle, static_name(&pair.join(" "))));
    let any = |touch| (touch, (Namespace::Zstyle, ANY.to_string()));
    let set = |name: &String| (Touch::Define, assigned(name));
    let Some((option, rest)) = values.split_first() else {
        return vec![any(Touch::Call)];
    };
    let pair = rest.get(..2);
    match option.as_str() {
        "-e" | "-" | "--" => pair
            .map(|pair| style(Touch::Define, pair))
            .into_iter()
            .collect(),
        "-s" | "-b" | "-a" => {
            let read = pair.map(|pair| style(Touch::Call, pair));
            read.into_iter().chain(rest.get(2).map(set)).collect()
        }
        "-t" | "-T" | "-m" => pair
            .map(|pair| style(Touch::Call, pair))
            .into_iter()
            .collect(),
        "-g" => {
            let read = rest
                .get(1..3)
                .map_or_else(|| any(Touch::Call), |pair| style(Touch::Call, pair));
            rest.first().map(set).into_iter().chain([read]).collect()
        }
        "-d" => match rest.split_first() {
            Some((pattern, styles)) if !styles.is_empty() => styles
                .iter()
                .map(|name| style(Touch::Define, &[pattern.clone(), name.clone()]))
                .collect(),
            _ => vec![any(Touch::Define)],
        },
        "-L" => vec![any(Touch::Call)],
        option if option.starts_with('-') => Vec::new(),
        _ => values
            .get(..2)
            .map(|pair| style(Touch::Define, pair))
            .into_iter()
            .collect(),
    }
}

// the words `printf` formats, after its options and the format
fn printf_reads(values: &[String]) -> Vec<(Touch, Key)> {
    let (_, rest) = options(values, "v", "");
    let words = rest.iter().skip(1);
    words.filter_map(|word| numbers_read(word)).collect()
}

// zsh reads the text of a substitution when it runs it, with the aliases there are then: each
// plain word of it may be one, or end in the suffix of one, which the build does not expand there
fn alias_reads(text: &str) -> Vec<(Touch, Key)> {
    let named = alias::words(text).flat_map(|word| {
        let suffix = word.rsplit_once('.').map(|(_, suffix)| suffix);
        std::iter::once(word).chain(suffix)
    });
    named
        .map(|word| (Touch::Call, (Namespace::Alias, word.to_string())))
        .collect()
}

// `=(list)` at the start of a word runs the list as any process substitution does; with more
// behind it the build does not say where the list ends
fn written_process(word: &Word) -> Option<std::result::Result<crate::syntax::Program, ()>> {
    let rest = word.text().strip_prefix("=(")?;
    let list = rest.strip_suffix(')').ok_or(());
    Some(list.and_then(|list| script::parse(list).map_err(drop)))
}

// `printf` reads the word for a number as arithmetic: a bare name is a parameter
fn numbers_read(operand: &str) -> Option<(Touch, Key)> {
    let named = operand.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
        && operand
            .chars()
            .all(|c| c == '_' || c.is_ascii_alphanumeric());
    named.then(|| (Touch::Call, (Namespace::Var, operand.to_string())))
}

fn style_applies(define: &str, read: &str) -> bool {
    let (Some((pattern, style)), Some((context, wanted))) =
        (define.rsplit_once(' '), read.rsplit_once(' '))
    else {
        return define == read;
    };
    let options = glob::MatchOptions {
        case_sensitive: true,
        require_literal_separator: false,
        require_literal_leading_dot: false,
    };
    style == wanted
        && expand::text_pattern(pattern, &Opaque)
            .is_none_or(|pattern| pattern.matches_with(context, options))
}

pub(super) fn options<'a>(
    values: &'a [String],
    takes: &str,
    numeric: &str,
) -> (Vec<(char, Option<&'a str>)>, Vec<&'a str>) {
    let number = |value: &&str| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
    let mut found = Vec::new();
    let mut rest = values.iter().map(String::as_str).peekable();
    while let Some(cluster) = rest.next_if(|value| value.len() > 1 && value.starts_with('-')) {
        if cluster == "--" {
            break;
        }
        for (at, letter) in cluster.char_indices().skip(1) {
            let attached = &cluster[at + letter.len_utf8()..];
            if takes.contains(letter) {
                let argument = match attached {
                    "" => rest.next(),
                    attached => Some(attached),
                };
                found.push((letter, argument));
                break;
            }
            found.push((letter, None));
            if numeric.contains(letter) {
                if attached.starts_with(|c: char| c.is_ascii_digit()) {
                    break;
                }
                if attached.is_empty() {
                    rest.next_if(number);
                }
            }
        }
    }
    (found, rest.collect())
}

pub(super) fn option_arguments<'a>(
    values: &'a [String],
    takes: &str,
    letter: char,
) -> impl Iterator<Item = &'a str> {
    let (found, _) = options(values, takes, "");
    found
        .into_iter()
        .filter(move |(option, _)| *option == letter)
        .filter_map(|(_, argument)| argument)
}

fn read_targets(values: &[String]) -> Vec<String> {
    let (found, mut names) = options(values, "du", "kt");
    if let Some(first) = names.first_mut() {
        *first = first.split('?').next().unwrap_or_default();
    }
    names.retain(|name| !name.is_empty());
    match names.is_empty() {
        true if found.iter().any(|(letter, _)| *letter == 'A') => vec!["reply".to_string()],
        true => vec!["REPLY".to_string()],
        false => names.into_iter().map(str::to_string).collect(),
    }
}

fn zparseopts_targets(values: &[String]) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = values.iter().map(String::as_str);
    let mut specs = Vec::new();
    while let Some(value) = rest.next() {
        match value {
            "-D" | "-E" | "-F" | "-K" | "-M" => {}
            "-" | "--" => break,
            option if option.starts_with("-a") || option.starts_with("-A") => {
                names.extend(match &option[2..] {
                    "" => rest.next(),
                    attached => Some(attached),
                });
            }
            spec => {
                specs.push(spec);
                break;
            }
        }
    }
    for spec in specs.into_iter().chain(rest) {
        if static_name(spec) == ANY {
            names.push(ANY);
            continue;
        }
        let mut escaped = false;
        let split = spec.char_indices().find(|(at, c)| {
            let found = *c == '=' && !escaped && *at > 0;
            escaped = *c == '\\' && !escaped;
            found
        });
        names.extend(split.map(|(at, _)| &spec[at + 1..]));
    }
    names.into_iter().map(str::to_string).collect()
}

pub(super) fn loop_assigned(node: &For) -> Vec<String> {
    let mut names: Vec<String> = node.vars.iter().map(|var| var.text().to_string()).collect();
    if let ForList::Arithmetic { init, cond, step } = &node.list {
        for expr in [init, cond, step] {
            names.extend(expansion_assigned(expr));
        }
    }
    names
}

pub(super) fn expansion_assigned(word: &Word) -> Vec<String> {
    word.expansions()
        .assigned
        .iter()
        .map(|assigned| match assigned {
            Assigned::Name(name) => name.clone(),
            Assigned::Dynamic => ANY.to_string(),
        })
        .collect()
}

fn covers(kind: Namespace, own: &str, name: &str) -> bool {
    may_be(own, name)
        || may_be(name, own)
        || (kind == Namespace::Bindkey && bindkey::covers(own, name))
}

pub(super) fn may_be(own: &str, name: &str) -> bool {
    let matches = |pattern: &str| {
        name.starts_with(MATCHING)
            || glob::Pattern::new(pattern).is_ok_and(|pattern| pattern.matches(name))
    };
    own == name || own == ANY || own.strip_prefix(MATCHING).is_some_and(matches)
}

// the names an `unset -m` or `unfunction -m` pattern covers
pub(super) fn matching(pattern: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-.:*?".contains(c);
    match !pattern.is_empty() && pattern.chars().all(plain) {
        true => format!("{MATCHING}{pattern}"),
        false => ANY.to_string(),
    }
}

pub(super) fn wild(name: &str) -> bool {
    name == ANY || name.starts_with(MATCHING)
}

fn shown(name: &str) -> String {
    name.trim_start_matches(MATCHING).to_string()
}

type Read<'a> = &'a dyn Fn(&Word, bool) -> Option<BTreeSet<String>>;

pub(super) fn expansion_touches(simple: &Simple, read: Read) -> Vec<(Touch, Key)> {
    let mut touches: Vec<(Touch, Key)> = substitution_reads(simple)
        .into_iter()
        .map(|key| (Touch::Call, key))
        .collect();
    if walk::mentions(simple, COMPS) {
        touches.push((Touch::Call, (Namespace::Var, NAMED.to_string())));
    }
    for (word, scalar) in expanded(simple) {
        let read = read(word, scalar);
        let named = named_directories(word.text());
        let unread = |(touch, key): &(Touch, Key)| {
            let name = key.1.trim_start_matches(ASKED);
            let name = name.split_once('[').map_or(name, |(base, _)| base);
            (*touch, key.0) == (Touch::Call, Namespace::Var)
                && key.1 != ANY
                && !named.iter().any(|directory| directory == name)
                && read.as_ref().is_some_and(|read| !read.contains(name))
        };
        touches.extend(
            text_touches(word)
                .into_iter()
                .filter(|touch| !unread(touch)),
        );
        touches.extend(numbers_read(word.text()).filter(|_| scalar));
    }
    touches.extend(redirect_touches(&simple.redirects));
    touches
}

fn expanded(simple: &Simple) -> impl Iterator<Item = (&Word, bool)> {
    let assigns = simple.assigns.iter().flat_map(|assign| {
        let (values, scalar) = match &assign.value {
            Value::Scalar(value) => (std::slice::from_ref(value), true),
            Value::Array(values) => (values.as_slice(), false),
        };
        let values = values.iter().map(move |value| (value, scalar));
        std::iter::once((&assign.name, false)).chain(values)
    });
    let redirected = simple.redirects.iter().flat_map(|redirect| {
        let body = redirect.heredoc.as_ref().map(|heredoc| &heredoc.body);
        std::iter::once(&redirect.target).chain(body)
    });
    let plain = simple.words.iter().chain(redirected);
    plain.map(|word| (word, false)).chain(assigns)
}

// records which parameters an expansion asked for
struct Reading<'a> {
    env: &'a dyn Env,
    read: RefCell<BTreeSet<String>>,
}

impl Env for Reading<'_> {
    fn var(&self, name: &str) -> Var {
        self.read.borrow_mut().insert(name.to_string());
        self.env.var(name)
    }

    fn option(&self, option: Opt) -> Option<bool> {
        self.env.option(option)
    }
}

// a word the build can work out depends on no parameter but the ones it asked for
fn read_by(word: &Word, scalar: bool, env: &dyn Env) -> Option<BTreeSet<String>> {
    let reading = Reading {
        env,
        read: RefCell::default(),
    };
    match scalar {
        true => expand::assigned(word, &reading).map(drop)?,
        false => expand::words(word, &reading).map(drop)?,
    }
    Some(reading.read.into_inner())
}

enum ShellCode {
    Read(Body),
    Unknown,
}

impl From<Option<Body>> for ShellCode {
    fn from(body: Option<Body>) -> Self {
        body.map_or(Self::Unknown, Self::Read)
    }
}

fn code_run_in_shell(
    name: &str,
    args: &[Word],
    env: &dyn Env,
    in_function: bool,
    open: &mut Vec<PathBuf>,
) -> Option<ShellCode> {
    if walk::modifier(name) {
        let (name, args) = args.split_first()?;
        return code_run_in_shell(&expand::arg(name, env)?, args, env, in_function, open);
    }
    let values: Option<Vec<String>> = args.iter().map(|arg| expand::arg(arg, env)).collect();
    let text = match Known::parse(name)? {
        Known::Eval => values.map(|values| values.join(" ")),
        Known::Source => {
            let path = values
                .and_then(|values| values.first().cloned())
                .filter(|path| path.starts_with('/'));
            let body = path.and_then(|path| file_body(Path::new(&path), in_function, open));
            return Some(body.into());
        }
        Known::Trap => {
            let (code, signals) = args.split_first()?;
            let runs = |signal: &Word| match expand::arg(signal, env).as_deref() {
                None | Some("DEBUG" | "ZERR" | "ERR") => Some(false),
                Some("EXIT" | "0") if !in_function => None,
                Some(_) => Some(true),
            };
            let code = expand::arg(code, env);
            return match signals.iter().filter_map(runs).collect::<Vec<_>>() {
                fired if fired.is_empty() || code.as_deref() == Some("-") => {
                    Some(ShellCode::Read(Body::default()))
                }
                fired if fired.iter().all(|exit| *exit) => Some(
                    code.and_then(|code| text_body(&code, in_function, open))
                        .into(),
                ),
                _ => Some(ShellCode::Unknown),
            };
        }
        Known::Emulate
            if args
                .iter()
                .any(|arg| runs_command(expand::arg(arg, env).as_deref())) =>
        {
            None
        }
        _ => return None,
    };
    Some(
        text.and_then(|text| text_body(&text, in_function, open))
            .into(),
    )
}

fn text_body(text: &str, in_function: bool, open: &mut Vec<PathBuf>) -> Option<Body> {
    let program = script::parse(text).ok()?;
    Some(read_body_in(&program.lists, in_function, open))
}

fn file_body(path: &Path, in_function: bool, open: &mut Vec<PathBuf>) -> Option<Body> {
    if open.iter().any(|file| file == path) {
        return None;
    }
    let text = match observe::read_to_string(path) {
        Ok(text) => text,
        Err(_) if !observe::exists(path) => return Some(Body::default()),
        Err(_) => return None,
    };
    open.push(path.to_path_buf());
    let body = text_body(&text, in_function, open);
    open.pop();
    body
}

fn substitution_reads(simple: &Simple) -> Vec<Key> {
    let mut out = Vec::new();
    let substitutions = expanded(simple).flat_map(|(word, _)| &word.expansions().substitutions);
    for substitution in substitutions {
        for (_, command) in walk::commands(&substitution.body.lists) {
            let Command::Simple(command) = command else {
                continue;
            };
            let values: Vec<String> = command
                .words
                .iter()
                .map(|word| expand::arg(word, &Opaque).unwrap_or_else(|| word.text().to_string()))
                .collect();
            if let Some((name, args)) = values.split_first() {
                out.extend(
                    command_touches(name, args)
                        .into_iter()
                        .filter_map(|(_, key)| (key.0 == Namespace::Bindkey).then_some(key)),
                );
            }
            out.extend(substitution_reads(command));
        }
    }
    out
}

// an entry named by a function's own parameters is any entry to the statement that calls it
fn unscope((kind, name): &mut Key) {
    let entry = name.split_once('[').filter(|_| *kind == Namespace::Var);
    if let Some((base, _)) = entry.filter(|(_, entry)| entry.contains('$')) {
        *name = format!("{base}[{ANY}]");
    }
}

// what code in a subshell reads; what it sets stays there, and what it may set it may read
fn reads(touches: Vec<(Touch, Key)>) -> impl Iterator<Item = (Touch, Key)> {
    touches
        .into_iter()
        .filter(|(touch, (_, name))| *touch == Touch::Call || wild(name))
        .map(|(_, key)| (Touch::Call, key))
}

pub(super) fn static_name(name: &str) -> String {
    if name.is_empty() || name.contains(['$', '`', '"', '\'', '(']) {
        ANY.to_string()
    } else {
        name.to_string()
    }
}

pub(super) fn assigned(name: &str) -> Key {
    assigned_in(name, &Opaque)
}

fn assigned_in(name: &str, env: &dyn Env) -> Key {
    let (base, subscript) = match name.split_once('[') {
        Some((base, rest)) => (base, Some(rest.strip_suffix(']').unwrap_or(rest))),
        None => (name, None),
    };
    let entry = |kind| {
        let entry = subscript.and_then(|subscript| expand::scalar(&script::word(subscript), env));
        (
            kind,
            entry.map_or_else(|| ANY.to_string(), |entry| static_name(&entry)),
        )
    };
    match static_name(base).as_str() {
        "functions" => entry(Namespace::Function),
        "options" => match entry(Namespace::Option) {
            (kind, name) if name == ANY => (kind, name),
            (kind, name) => (kind, option_name(&name)),
        },
        "aliases" | "galiases" | "saliases" => entry(Namespace::Alias),
        COMPS => entry(Namespace::Completion),
        base => (Namespace::Var, tied(base).unwrap_or(base).to_string()),
    }
}

// reading the table compinit fills also reads the completion of the command named
fn bound_read(name: &str, env: &dyn Env) -> Option<Key> {
    let (base, subscript) = name.split_once('[').unwrap_or((name, ""));
    if base != COMPS || name == NAMED {
        return None;
    }
    let subscript = subscript.strip_suffix(']');
    let entry = subscript.and_then(|entry| expand::scalar(&script::word(entry), env));
    let entry = entry.map_or_else(|| ANY.to_string(), |entry| static_name(&entry));
    Some((Namespace::Completion, entry))
}

// reading one of zsh's tables reads what it lists
fn read(name: &str, env: &dyn Env) -> Key {
    let (base, subscript) = match name.split_once('[') {
        Some((base, rest)) => (base, Some(rest.strip_suffix(']').unwrap_or(rest))),
        None => (name, None),
    };
    let entry = |kind| {
        let entry = subscript.and_then(|subscript| expand::scalar(&script::word(subscript), env));
        (
            kind,
            entry.map_or_else(|| ANY.to_string(), |entry| static_name(&entry)),
        )
    };
    match base {
        "functions" | "dis_functions" | "functions_source" | "dis_functions_source" => {
            entry(Namespace::Function)
        }
        "aliases" | "galiases" | "saliases" | "dis_aliases" | "dis_galiases" | "dis_saliases" => {
            entry(Namespace::Alias)
        }
        "widgets" => entry(Namespace::Widget),
        "parameters" => entry(Namespace::Var),
        "options" => match entry(Namespace::Option) {
            (kind, name) if name == ANY => (kind, name),
            (kind, name) => (kind, option_name(&name)),
        },
        "keymaps" => (Namespace::Bindkey, format!("{ANY} {ANY}")),
        "builtins" | "dis_builtins" => (Namespace::Module, ANY.to_string()),
        "modules" => entry(Namespace::Module),
        "commands" => (Namespace::Var, "path".to_string()),
        base => (Namespace::Var, tied(base).unwrap_or(base).to_string()),
    }
}

// a command zsh has to start is looked up on the path and handed the exported variables
fn started(name: &str) -> Vec<(Touch, Key)> {
    match () {
        () if HARMLESS.contains(&name) || SHIPPED.contains(&name) => Vec::new(),
        () if BUILTINS.contains(&name) => unmodelled(name),
        () if modules::of_builtin(name).is_some() => {
            modules::builtin_reads(name).into_iter().collect()
        }
        () => external(name),
    }
}

// a builtin the build keeps no account of may set what any later statement goes by
fn unmodelled(name: &str) -> Vec<(Touch, Key)> {
    let setting = (Touch::Define, (Namespace::Setting, name.to_string()));
    std::iter::once(setting)
        .chain(modules::builtin_reads(name))
        .collect()
}

fn external(name: &str) -> Vec<(Touch, Key)> {
    if FILE_UTILITIES.contains(&name) {
        return Vec::new();
    }
    vec![
        (Touch::Call, (Namespace::Var, "path".to_string())),
        (Touch::Call, (Namespace::Exported, ANY.to_string())),
    ]
}

// what these do to files is the same wherever they are found and whatever is exported
const FILE_UTILITIES: &[&str] = &[
    "cat", "chmod", "cp", "ln", "mkdir", "mv", "rm", "rmdir", "tee", "touch",
];

// builtins that change nothing a later statement could tell, beyond what their words name
const HARMLESS: &[&str] = &[
    "-",
    ".",
    ":",
    "[",
    "bg",
    "break",
    "builtin",
    "bye",
    "command",
    "compadd",
    "comparguments",
    "compcall",
    "compdescribe",
    "compfiles",
    "compgroups",
    "compquote",
    "compset",
    "comptags",
    "comptry",
    "compvalues",
    "continue",
    "disown",
    "echo",
    "exec",
    "exit",
    "false",
    "fg",
    "jobs",
    "log",
    "logout",
    "nocorrect",
    "noglob",
    "pwd",
    "return",
    "suspend",
    "test",
    "times",
    "true",
    "type",
    "wait",
    "whence",
    "where",
    "which",
    "zcompile",
];

// functions zsh ships that the build has an account of
const SHIPPED: &[&str] = &[
    "add-zle-hook-widget",
    "add-zsh-hook",
    "bashcompinit",
    "colors",
    "compaudit",
    "compinit",
    "is-at-least",
    "regexp-replace",
    "select-word-style",
    "zrecompile",
];

const BUILTINS: &[&str] = &[
    "-",
    ".",
    ":",
    "[",
    "alias",
    "autoload",
    "bg",
    "bindkey",
    "break",
    "builtin",
    "bye",
    "cd",
    "chdir",
    "command",
    "compadd",
    "comparguments",
    "compcall",
    "compctl",
    "compdef",
    "compdescribe",
    "compfiles",
    "compgroups",
    "compquote",
    "compset",
    "comptags",
    "comptry",
    "compvalues",
    "continue",
    "declare",
    "dirs",
    "disable",
    "disown",
    "echo",
    "echotc",
    "echoti",
    "emulate",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "float",
    "functions",
    "getln",
    "getopts",
    "hash",
    "history",
    "integer",
    "jobs",
    "kill",
    "let",
    "limit",
    "local",
    "log",
    "logout",
    "noglob",
    "nocorrect",
    "popd",
    "print",
    "printf",
    "private",
    "pushd",
    "pushln",
    "pwd",
    "r",
    "read",
    "readonly",
    "rehash",
    "return",
    "sched",
    "set",
    "setopt",
    "shift",
    "source",
    "stat",
    "strftime",
    "suspend",
    "syserror",
    "sysopen",
    "sysread",
    "sysseek",
    "syswrite",
    "test",
    "times",
    "trap",
    "true",
    "ttyctl",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unfunction",
    "unhash",
    "unlimit",
    "unset",
    "unsetopt",
    "vared",
    "wait",
    "whence",
    "where",
    "which",
    "zcompile",
    "zcurses",
    "zformat",
    "zftp",
    "zgetattr",
    "zle",
    "zlistattr",
    "zmodload",
    "zparseopts",
    "zprof",
    "zpty",
    "zregexparse",
    "zselect",
    "zsetattr",
    "zsocket",
    "zstat",
    "zstyle",
    "zsystem",
    "ztcp",
    "ztie",
    "zuntie",
];

fn tied(name: &str) -> Option<&'static str> {
    match name {
        "PATH" => Some("path"),
        "FPATH" => Some("fpath"),
        _ => None,
    }
}

pub(super) fn assigns(lists: &[List], name: &str) -> bool {
    read_body(lists, false).names.defines_var(name)
}

fn defined_by(body: &Rc<[List]>, under: Under) -> Function {
    Function {
        file: PathBuf::new(),
        fingerprint: fingerprint(body),
        body: body.clone(),
        under,
    }
}

fn function_body(lists: &[List], open: &mut Vec<PathBuf>) -> Body {
    Body {
        lists: lists.into(),
        ..read_body_in(lists, true, open)
    }
}

fn read_body(lists: &[List], in_function: bool) -> Body {
    read_body_in(lists, in_function, &mut Vec::new())
}

fn read_body_in(lists: &[List], in_function: bool, open: &mut Vec<PathBuf>) -> Body {
    let commands = walk::commands(lists);
    let simples: Vec<&Simple> = commands
        .iter()
        .filter_map(|(_, command)| match command {
            Command::Simple(simple) => Some(simple),
            _ => None,
        })
        .collect();
    let locals: BTreeSet<String> = simples
        .iter()
        .filter(|_| in_function)
        .flat_map(|simple| declared_locals(simple))
        .collect();
    let mut locals = locals;
    let local_options = in_function && walk::sets_local_options(lists);
    let mut names = Names::default();
    let mut anonymous = Vec::new();
    let mut functions = BTreeMap::new();
    let mut touches: Vec<(Touch, Key)> = Vec::new();
    let mut subshells = forked_bodies(lists, in_function, open, &mut touches);
    for (_, command) in &commands {
        match command {
            Command::Subshell(body) => {
                subshells.push(read_body_in(&body.lists, in_function, open));
            }
            Command::Function(node) if node.is_anonymous() => {
                anonymous.push(read_body_in(&node.body.lists, true, open));
            }
            Command::Function(node) => {
                let body = function_body(&node.body.lists, open);
                for name in &node.names {
                    names
                        .defined
                        .insert((Namespace::Function, name.text().to_string()));
                    functions.insert(name.text().to_string(), body.clone());
                }
            }
            command => touches.extend(node_touches(command)),
        }
    }
    for simple in &simples {
        let invoked = walk::invoked(&simple.words);
        let values: Vec<String> = invoked
            .iter()
            .map(|word| expand::arg(word, &Opaque).unwrap_or_else(|| word.text().to_string()))
            .collect();
        let bare = simple.words.is_empty().then_some(&simple.assigns);
        touches.extend(
            bare.into_iter()
                .flatten()
                .map(|assign| (Touch::Define, assigned(assign.name.text()))),
        );
        touches.extend(expansion_touches(simple, &|_, _| None));
        let code = match (values.first(), invoked.get(1..)) {
            (Some(name), Some(args)) => code_run_in_shell(name, args, &Opaque, in_function, open),
            _ => None,
        };
        match code {
            Some(ShellCode::Read(child)) => {
                touches.extend(
                    child
                        .names
                        .touches()
                        .map(|(touch, key)| (touch, key.clone())),
                );
                locals.extend(child.locals);
                functions.extend(child.functions);
                anonymous.extend(child.anonymous);
                subshells.extend(child.subshells);
            }
            Some(ShellCode::Unknown) => touches.extend(unknown()),
            None => match (values.split_first(), invoked.get(1..)) {
                (Some((name, _)), Some(args)) if options_hidden(name, args, &Opaque) => {
                    touches.extend(unknown());
                }
                (Some((name, args)), _) => touches.extend(command_touches(name, args)),
                _ => {}
            },
        }
    }
    for (touch, key) in touches {
        match (touch, key) {
            (_, (Namespace::Var, name)) if locals.contains(&name) => {}
            (_, (Namespace::Option, _)) if local_options => {}
            (touch, key) => names.insert(touch, key),
        }
    }
    Body {
        names,
        locals,
        anonymous,
        subshells,
        functions,
        lists: Rc::default(),
    }
}

// the code the words of a body run in a shell of their own, and the aliases zsh reads it with
fn forked_bodies(
    lists: &[List],
    in_function: bool,
    open: &mut Vec<PathBuf>,
    touches: &mut Vec<(Touch, Key)>,
) -> Vec<Body> {
    let mut bodies: Vec<Body> = walk::forked(lists)
        .into_iter()
        .map(|forked| read_body_in(forked, in_function, open))
        .collect();
    for word in walk::forking(lists) {
        touches.extend(alias_reads(word.text()));
        match written_process(word) {
            Some(Ok(program)) => bodies.push(read_body_in(&program.lists, in_function, open)),
            Some(Err(())) => touches.extend(unknown()),
            None => {}
        }
    }
    bodies
}

// the names a declaration in a function makes local: none with `-g`, `export`, or options the build cannot read
fn declared_locals(simple: &Simple) -> Vec<String> {
    let Some((command, args)) = walk::invoked(&simple.words).split_first() else {
        return Vec::new();
    };
    let arguments = Arguments::read(args, &Opaque, true);
    let global = arguments.unknown || arguments.flags().contains('g');
    let local = match walk::named(command.text()) {
        Some(Known::Local) => true,
        Some(command) => command.declares() && command != Known::Export && !global,
        None => false,
    };
    let names = arguments.operands.iter().filter_map(|operand| {
        let text = operand
            .value
            .as_deref()
            .unwrap_or_else(|| operand.word.text());
        let name = text.split(['=', '[']).next().unwrap_or(text);
        (static_name(name) != ANY).then(|| name.to_string())
    });
    match local {
        true => names.collect(),
        false => Vec::new(),
    }
}

// a builtin whose options the build reads, run with an option word it cannot expand
fn options_hidden(name: &str, args: &[Word], env: &dyn Env) -> bool {
    let reads = match Known::parse(name) {
        Some(command) => command.takes_options(),
        None => builtin_touches(name, &[], LETTERS).is_some(),
    };
    reads && Arguments::read(args, env, true).hidden
}

#[cfg(test)]
#[path = "../../tests/unit/compile/ledger_tests.rs"]
mod tests;
