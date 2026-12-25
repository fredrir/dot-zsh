//! What startup code defines and calls, in execution order, for deferral and for code the build does not follow.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::syntax::{
    Assign, Assigned, Command, For, ForList, List, Simple, Value, Word, fingerprint,
};

use super::arguments::{Arguments, runs_command};
use super::changes::{
    builtin_touches, declare_touches, expression_assigned, for_touches, node_touches,
    redirect_touches, table_touches, text_touches, unknown,
};
use super::rules::Helper;
use super::{Compiler, Cx, bindkey};
use crate::diag::Undeferred;
use crate::eval::expand::{self, Env, Opaque, Var};
use crate::eval::state::Function;
use crate::exec::observe;
use crate::syntax::known::Known;
use crate::syntax::script;
use crate::syntax::walk::{self, option_name};

pub(super) const ANY: &str = "*";

const LETTERS: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

pub(super) const COMPS: &str = "_comps";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Namespace {
    Alias,
    Bindkey,
    Completion,
    Function,
    Option,
    Var,
    Widget,
    Zstyle,
}

impl Namespace {
    fn name(self) -> &'static str {
        match self {
            Namespace::Alias => "alias",
            Namespace::Bindkey => "bindkey",
            Namespace::Completion => "completion",
            Namespace::Function => "function",
            Namespace::Option => "option",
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
    Ends,
}

pub(super) type Key = (Namespace, String);

#[derive(Debug, Default, Clone)]
pub(super) struct Names {
    pub defined: BTreeSet<Key>,
    called: BTreeSet<Key>,
}

impl Names {
    pub(super) fn conflict(&self, touch: Touch, (kind, name): &Key) -> Option<Undeferred> {
        if touch == Touch::Ends {
            return Some(Undeferred::EndsLater);
        }
        let found = |set: &BTreeSet<Key>, covers: &dyn Fn(&str) -> bool| {
            set.iter()
                .find(|own| own.0 == *kind && covers(&own.1))
                .map(|own| {
                    let (kind, name) = (kind.name(), name.clone());
                    match own.1 == ANY {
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

    pub(super) fn touches(&self) -> impl Iterator<Item = (Touch, &Key)> {
        let defined = self.defined.iter().map(|key| (Touch::Define, key));
        defined.chain(self.called.iter().map(|key| (Touch::Call, key)))
    }

    pub(super) fn defines_var(&self, name: &str) -> bool {
        self.defined.contains(&(Namespace::Var, name.to_string()))
    }
}

#[derive(Debug, Clone, Default)]
struct Body {
    names: Names,
    locals: BTreeSet<String>,
    anonymous: Vec<Body>,
    functions: BTreeMap<String, Body>,
    lists: Rc<[List]>,
}

#[derive(Debug)]
pub(super) struct Unit {
    pub head: String,
    pub tail: String,
    pub place: PathBuf,
    pub names: Names,
    pub after: usize,
}

#[derive(Debug, Default)]
pub(super) struct Ledger {
    collecting: Option<Names>,
    pub events: Vec<(Touch, Key)>,
    pub units: Vec<Unit>,
    bodies: BTreeMap<String, Body>,
    replaced: Vec<(String, Option<Body>)>,
    pub compinit: Option<usize>,
}

pub(super) struct Mark {
    len: (usize, usize, usize),
    collecting: Option<Names>,
}

impl Ledger {
    pub(super) fn mark(&self) -> Mark {
        Mark {
            len: self.len(),
            collecting: self.collecting.clone(),
        }
    }

    pub(super) fn reset(&mut self, mark: Mark) {
        self.truncate(mark.len);
        self.collecting = mark.collecting;
    }

    pub(super) fn collecting(&self) -> Option<&Names> {
        self.collecting.as_ref()
    }

    pub(super) fn len(&self) -> (usize, usize, usize) {
        (self.events.len(), self.units.len(), self.replaced.len())
    }

    pub(super) fn truncate(&mut self, (events, units, replaced): (usize, usize, usize)) {
        self.events.truncate(events);
        self.units.truncate(units);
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

    pub(super) fn has_body(&self, name: &str) -> bool {
        self.bodies.contains_key(name)
    }

    pub(super) fn forget_bodies(&mut self) {
        let names: Vec<String> = self.bodies.keys().cloned().collect();
        for name in names {
            self.set_body(&name, None);
        }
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
        opaque: &dyn Fn(&str, bool) -> bool,
    ) -> (Vec<(Touch, Key)>, BTreeMap<String, Body>) {
        let mut seen = BTreeSet::new();
        let mut defined: BTreeMap<&str, &Body> = BTreeMap::new();
        let mut pending = vec![(body, BTreeSet::new())];
        let mut out = Vec::new();
        while let Some((body, locals)) = pending.pop() {
            defined.extend(
                body.functions
                    .iter()
                    .map(|(name, body)| (name.as_str(), body)),
            );
            let inner: BTreeSet<String> = locals.union(&body.locals).cloned().collect();
            pending.extend(body.anonymous.iter().map(|body| (body, inner.clone())));
            for (touch, key) in body.names.touches() {
                match (touch, key) {
                    (_, (Namespace::Var, var)) if locals.contains(var) => continue,
                    (Touch::Call, (Namespace::Function, callee)) => {
                        let nested = defined.get(callee.as_str()).copied();
                        let called = nested.or_else(|| self.bodies.get(callee));
                        if nested.is_none() && (callee == ANY || opaque(callee, called.is_some())) {
                            out.extend(unknown());
                        } else if let Some(called) = called
                            && seen.insert((callee, inner.clone()))
                        {
                            pending.push((called, inner.clone()));
                        }
                    }
                    _ => {}
                }
                out.push((touch, key.clone()));
            }
        }
        let defined = defined
            .into_iter()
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
        let result = run(self, &cx.suspend_deferral());
        let names =
            std::mem::replace(&mut self.progress.ledger.collecting, outer).unwrap_or_default();
        (result, names)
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
                        self.progress.ledger.running(body, &opaque)
                    }
                    called if opaque(name, called.is_some()) => (unknown(), BTreeMap::new()),
                    _ => (Vec::new(), BTreeMap::new()),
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
        for (name, body) in functions {
            match defined.contains(&name) {
                true => self.progress.state.define_opaque(&name),
                false => self
                    .progress
                    .state
                    .define_function(&name, defined_by(&body.lists)),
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
            if key.0 == Namespace::Var && key.1.starts_with('$') {
                continue;
            }
            if key.0 == Namespace::Var && self.progress.state.is_local(&key.1) {
                continue;
            }
            if (touch, key.0) == (Touch::Define, Namespace::Function)
                && self.progress.ledger.bodies.contains_key(&key.1)
            {
                self.progress.ledger.set_body(&key.1, None);
            }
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
        self.record_body(&body)
    }

    pub(super) fn record_end(&mut self) {
        if self.progress.ledger.collecting.is_none() {
            let key = (Namespace::Var, ANY.to_string());
            self.progress.ledger.event(Touch::Ends, key);
        }
    }

    pub(super) fn record_call(&mut self, name: &str) -> Vec<(Touch, Key)> {
        let touches = vec![(Touch::Call, (Namespace::Function, name.to_string()))];
        self.record(touches.clone());
        touches
    }

    pub(super) fn record_node(&mut self, command: &Command) -> Vec<(Touch, Key)> {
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
        let touches = self.resolve_arithmetic_values(for_touches(node));
        self.alias_touches(&touches, false);
        self.record(touches.clone());
        touches
    }

    pub(super) fn record_expansions(&mut self, simple: &Simple) -> Vec<(Touch, Key)> {
        let mut out = Vec::new();
        for (touch, key) in self.resolve_arithmetic_values(expansion_touches(simple)) {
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
            for var in helper.assigns() {
                self.record_assign(var, false);
            }
            return Vec::new();
        }
        if options_hidden(name, args, &self.progress.state) {
            return self.record_unknown();
        }
        let values: Vec<String> = args
            .iter()
            .map(|arg| {
                expand::arg(arg, &self.progress.state).unwrap_or_else(|| arg.text().to_string())
            })
            .collect();
        let code = match Known::parse(name) {
            Some(command) if command.declares() => return Vec::new(),
            Some(Known::Trap) if self.exit_trap(args) => return Vec::new(),
            Some(Known::Trap | Known::Emulate) => {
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
            Some(ShellCode::Read(body)) => self.record_body(&body),
            Some(ShellCode::Unknown) => self.record_unknown(),
            None => {
                let mut out = Vec::new();
                for (touch, key) in command_touches(name, &values) {
                    out.extend(self.touch_with(touch, key, aliases_applied));
                }
                out
            }
        }
    }

    fn record_body(&mut self, body: &Body) -> Vec<(Touch, Key)> {
        let state = &self.progress.state;
        let opaque = |name: &str, read: bool| state.opaque(name, read);
        let (touches, functions) = self.progress.ledger.running(body, &opaque);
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
        self.progress
            .state
            .define_function(name, defined_by(&body.lists));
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
    if walk::modifier(name) {
        return values
            .split_first()
            .map(|(name, rest)| command_touches(name, rest))
            .unwrap_or_default();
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
        Some(Known::Printf) => option_arguments(values, "v", 'v').map(assign).collect(),
        Some(Known::Getopts) => values
            .get(1)
            .map(String::as_str)
            .into_iter()
            .chain(["OPTARG", "OPTIND"])
            .map(assign)
            .collect(),
        Some(Known::Let) => values
            .iter()
            .flat_map(|value| expression_assigned(value))
            .map(|name| assign(&name))
            .collect(),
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
        Some(Known::Zle) => {
            let widget = match values.first().map(String::as_str) {
                Some("-N" | "-C" | "-D") => values.get(1),
                Some("-A") => values.get(2),
                _ => None,
            };
            widget
                .map(|widget| define(Namespace::Widget, widget))
                .into_iter()
                .collect()
        }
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
            .map(|hook| define(Namespace::Var, &format!("{hook}_functions")))
            .collect(),
        Some(Known::Bindkey) => bindkey::touches(values),
        _ if static_name(name) == ANY => unknown(),
        _ => builtin_touches(name, values, &flags)
            .unwrap_or_else(|| vec![(Touch::Call, (Namespace::Function, name.to_string()))]),
    }
}

fn zstyle_touches(values: &[String]) -> Vec<(Touch, Key)> {
    let style = |touch, pair: &[String]| (touch, (Namespace::Zstyle, static_name(&pair.join(" "))));
    let any = |touch| (touch, (Namespace::Zstyle, ANY.to_string()));
    let set = |name: &String| (Touch::Define, assigned(name));
    let Some((option, rest)) = values.split_first() else {
        return Vec::new();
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
        option if option.starts_with('-') => Vec::new(),
        _ => values
            .get(..2)
            .map(|pair| style(Touch::Define, pair))
            .into_iter()
            .collect(),
    }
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
    own == name
        || own == ANY
        || name == ANY
        || (kind == Namespace::Bindkey && bindkey::covers(own, name))
}

pub(super) fn expansion_touches(simple: &Simple) -> Vec<(Touch, Key)> {
    let mut touches: Vec<(Touch, Key)> = substitution_reads(simple)
        .into_iter()
        .map(|key| (Touch::Call, key))
        .collect();
    if walk::mentions(simple, COMPS) {
        touches.push((Touch::Call, (Namespace::Var, COMPS.to_string())));
    }
    for word in expanded(simple) {
        touches.extend(text_touches(word));
    }
    touches.extend(redirect_touches(&simple.redirects));
    touches
}

fn expanded(simple: &Simple) -> impl Iterator<Item = &Word> {
    let assigns = simple.assigns.iter().flat_map(|assign| {
        let values = match &assign.value {
            Value::Scalar(value) => std::slice::from_ref(value),
            Value::Array(values) => values.as_slice(),
        };
        std::iter::once(&assign.name).chain(values)
    });
    let redirected = simple.redirects.iter().flat_map(|redirect| {
        let body = redirect.heredoc.as_ref().map(|heredoc| &heredoc.body);
        std::iter::once(&redirect.target).chain(body)
    });
    simple.words.iter().chain(assigns).chain(redirected)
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
                Some("EXIT" | "0") if in_function => Some(true),
                Some(_) => None,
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
    let substitutions = expanded(simple).flat_map(|word| &word.expansions().substitutions);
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
        "PATH" => (Namespace::Var, "path".to_string()),
        "FPATH" => (Namespace::Var, "fpath".to_string()),
        base => (Namespace::Var, base.to_string()),
    }
}

pub(super) fn assigns(lists: &[List], name: &str) -> bool {
    read_body(lists, false).names.defines_var(name)
}

fn defined_by(body: &Rc<[List]>) -> Function {
    Function {
        file: PathBuf::new(),
        fingerprint: fingerprint(body),
        body: body.clone(),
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
    for (_, command) in &commands {
        match command {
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
        touches.extend(expansion_touches(simple));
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
            (Touch::Call, key) => {
                names.called.insert(key);
            }
            (_, key) => {
                names.defined.insert(key);
            }
        }
    }
    Body {
        names,
        locals,
        anonymous,
        functions,
        lists: Rc::default(),
    }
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
