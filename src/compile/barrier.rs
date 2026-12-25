//! Places where the bundle runs what is queued so far before going on. A
//! statement only some paths reach, whose effects a queued unit has to come
//! before, gets the queue run ahead of it, so the unit stays queued on every
//! other path. A place is a statement, or a link of an `&&`/`||` chain, in
//! text the bundle runs once as written: the top level of a file, or a
//! function run where it stands whose locals no queued unit touches and which
//! leaves options as they are when it returns. Never the body of a named
//! function, a loop or a redirection.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use super::ledger::{ANY, Key, Namespace, Touch};
use super::scope::Reach;
use super::{Compiler, Cx};
use crate::eval::expand::{self, Env};
use crate::eval::options::Opt;
use crate::syntax::edits::Edits;
use crate::syntax::known::Known;
use crate::syntax::script::Script;
use crate::syntax::walk::option_sense;
use crate::syntax::{List, Logic, Word};

pub(super) const DRAIN: &str = include_str!("../../assets/drain.zsh");

const CALL: &str = "_dot_zsh_drain";

// a place where the bundle runs what is queued so far, ahead of code some paths reach
#[derive(Debug)]
pub(super) struct Barrier {
    pub drain: usize,
    script: usize,
    offset: usize,
    token: String,
    link: Option<Logic>,
    place: Option<String>,
    options: Vec<usize>,
    undone: bool,
}

// a function being walked: the parameters it has made local, and the barriers inside it
#[derive(Debug, Default)]
pub(super) struct Scoped {
    locals: BTreeSet<String>,
    unknown: bool,
    drains: Vec<usize>,
}

// a place being walked, which becomes a barrier if what it runs has to follow a queued unit
pub(super) struct Opened {
    drain: usize,
    at: usize,
    script: usize,
    offset: usize,
    link: Option<Logic>,
    place: Option<String>,
    locals: BTreeSet<String>,
    options: Vec<usize>,
}

// the stretches of events that follow a barrier the bundle keeps
#[derive(Debug, Default)]
pub(super) struct Cover {
    spans: Vec<Span>,
}

// the events a barrier comes before, and where a unit has to be queued from to run at it
#[derive(Debug)]
struct Span {
    drain: usize,
    events: Range<usize>,
    floor: usize,
}

// where each option is set, in order, with what a plain `setopt` or `unsetopt` set it to
type Settings<'a> = BTreeMap<&'a str, Vec<(usize, Option<bool>)>>;

impl Cover {
    // the innermost barrier that runs a unit queued at `queued` ahead of the event at `at`
    pub(super) fn before(&self, queued: usize, at: usize) -> Option<usize> {
        self.innermost(queued, |span| span.start < at && at < span.end)
    }

    // the same for a unit that stays where the sources run it, after the events before `after`
    pub(super) fn before_unit(&self, queued: usize, after: usize) -> Option<usize> {
        self.innermost(queued, |span| span.start < after && after <= span.end)
    }

    fn innermost(&self, queued: usize, holds: impl Fn(&Range<usize>) -> bool) -> Option<usize> {
        let runs = |span: &&Span| span.floor <= queued && queued <= span.events.start;
        let spans = self.spans.iter().filter(runs);
        let holding = spans.filter(|span| holds(&span.events));
        let innermost = holding.max_by_key(|span| span.events.start);
        innermost.map(|span| span.drain)
    }

    // where the barrier stands, and where a unit has to be queued from to run at it
    pub(super) fn reach(&self, drain: usize) -> Option<(usize, usize)> {
        let span = self.spans.iter().find(|span| span.drain == drain)?;
        Some((span.floor, span.events.start))
    }

    pub(super) fn without(&mut self, drains: &BTreeSet<usize>) {
        self.spans.retain(|span| !drains.contains(&span.drain));
    }

    // whether a barrier may have run what was queued at `from` before the place `to`
    pub(super) fn between(&self, from: usize, to: usize) -> bool {
        let starts = self.spans.iter().map(|span| span.events.start);
        starts.into_iter().any(|start| from <= start && start < to)
    }
}

impl Compiler {
    pub(super) fn open_barrier(
        &mut self,
        script: &Script,
        list: &List,
        link: Option<(Logic, usize)>,
        cx: &Cx,
    ) -> Option<Opened> {
        let ledger = &self.progress.ledger;
        if !self.drains_here(cx) || ledger.units.is_empty() || ledger.collecting().is_some() {
            return None;
        }
        let text = script.text.get(list.span.clone())?;
        if text.contains("pipestatus") || reads_last_word(text) {
            return None;
        }
        let ledger = &mut self.progress.ledger;
        ledger.drains += 1;
        let queued = ledger.units.first().map_or(0, |unit| unit.after);
        let sets_option =
            |(touch, key): &(Touch, Key)| *touch == Touch::Define && key.0 == Namespace::Option;
        let options = (queued..ledger.events.len()).filter(|at| sets_option(&ledger.events[*at]));
        let opened = Opened {
            drain: ledger.drains,
            at: ledger.events.len(),
            script: script.text.as_ptr().addr(),
            offset: link.map_or(list.span.start, |(_, offset)| offset),
            link: link.map(|(operator, _)| operator),
            place: cx.location(),
            locals: self
                .scopes
                .iter()
                .flat_map(|scope| &scope.locals)
                .cloned()
                .collect(),
            options: options.collect(),
        };
        ledger.events.push((Touch::Drain(opened.drain), marker()));
        Some(opened)
    }

    // code some paths skip, whose text the bundle keeps and runs once
    fn drains_here(&self, cx: &Cx) -> bool {
        let scope = &cx.scope;
        let returned = |exits: &Vec<_>| !exits.is_empty();
        let top = self.scopes.iter().all(|scope| !scope.unknown);
        let kept = !cx.analysis && !scope.dead && !self.dead && scope.loops == 0;
        let some_paths = match scope.reach {
            Reach::Redirected => false,
            Reach::Sometimes => true,
            Reach::Always => self.progress.exits.last().is_some_and(returned),
        };
        top && kept && !scope.deferral_suspended && some_paths
    }

    // whether every path through startup runs the statement, once
    pub(super) fn on_every_path(&self, cx: &Cx) -> bool {
        let scope = &cx.scope;
        let returned = self.progress.exits.iter().any(|exits| !exits.is_empty());
        matches!(scope.reach, Reach::Always) && scope.loops == 0 && !returned && !self.dead
    }

    // the barrier stands when a unit queued before it is touched by what ran since
    pub(super) fn close_barrier(&mut self, opened: Option<Opened>) -> Option<usize> {
        let opened = opened?;
        let ledger = &self.progress.ledger;
        if ledger.events.get(opened.at) != Some(&(Touch::Drain(opened.drain), marker())) {
            return None;
        }
        let known = ledger
            .barriers
            .iter()
            .find(|barrier| (barrier.script, barrier.offset) == (opened.script, opened.offset))
            .map(|barrier| barrier.drain);
        if let Some(drain) = known {
            self.progress.ledger.events[opened.at].0 = Touch::Drain(drain);
            return Some(drain);
        }
        if !self.follows_queued(opened.at, &opened.locals) {
            return None;
        }
        for scope in &mut self.scopes {
            scope.drains.push(opened.drain);
        }
        self.progress.ledger.barriers.push(Barrier {
            drain: opened.drain,
            script: opened.script,
            offset: opened.offset,
            token: format!(": __dz_barrier_{}{}", opened.drain, joint(opened.link)),
            link: opened.link,
            place: opened.place,
            options: opened.options,
            undone: false,
        });
        Some(opened.drain)
    }

    pub(super) fn enter_function(&mut self) {
        self.progress.state.push_frame();
        self.scopes.push(Scoped::default());
    }

    // a function that may put options back as it returns undoes what a unit run inside it set
    pub(super) fn leave_scope(&mut self) {
        let Some(scope) = self.scopes.pop() else {
            return;
        };
        if self.progress.state.option(Opt::LocalOptions) == Some(false) && !scope.unknown {
            return;
        }
        for barrier in &mut self.progress.ledger.barriers {
            barrier.undone |= scope.drains.contains(&barrier.drain);
        }
    }

    pub(super) fn declare_local(&mut self, name: &str) {
        self.progress.state.declare_local(name);
        if let Some(scope) = self.scopes.last_mut().filter(|_| !self.dead) {
            scope.locals.insert(name.to_string());
        }
    }

    // code the build cannot read, or a declaration whose names it cannot, may make anything local
    pub(super) fn declare_unknown(&mut self, local: bool) {
        if let Some(scope) = self.scopes.last_mut().filter(|_| local && !self.dead) {
            scope.unknown = true;
        }
    }

    pub(super) fn rejoin(&mut self, drain: Option<usize>) {
        if let Some(drain) = drain {
            let ledger = &mut self.progress.ledger;
            ledger.events.push((Touch::Rejoin(drain), marker()));
        }
    }

    // whether what ran since, outside a barrier already standing, touches a unit queued before,
    // when every such unit can run here without meeting a local of the functions around it
    fn follows_queued(&self, at: usize, locals: &BTreeSet<String>) -> bool {
        let ledger = &self.progress.ledger;
        let mut before = ledger.units.iter().filter(|unit| unit.after <= at);
        let completion =
            ledger.compinit.is_some() && locals.iter().any(|name| name.starts_with('_'));
        if completion || before.any(|unit| unit.names.shadowed_by(locals)) {
            return false;
        }
        let standing = |drain: &usize| {
            ledger
                .barriers
                .iter()
                .any(|barrier| barrier.drain == *drain)
        };
        let mut inside = None;
        ledger.events[at + 1..].iter().any(|(touch, key)| {
            let touch = match (touch, inside) {
                (Touch::Rejoin(drain), Some(open)) if *drain == open => {
                    inside = None;
                    None
                }
                (Touch::Drain(drain), None) if standing(drain) => {
                    inside = Some(*drain);
                    None
                }
                (Touch::Queued(_), None) => Some(Touch::Define),
                (Touch::Asked(_), None) => Some(Touch::Call),
                (Touch::Define | Touch::Call | Touch::Ends, None) => Some(*touch),
                _ => None,
            };
            let mut queued = ledger.units.iter().filter(|unit| unit.after <= at);
            touch.is_some_and(|touch| queued.any(|unit| unit.names.conflict(touch, key).is_some()))
        })
    }

    // a file's barriers are written into its text once the file is walked
    pub(super) fn place_barriers(&mut self, script: &Script, from: usize, edits: &mut Edits) {
        let address = script.text.as_ptr().addr();
        for barrier in self.progress.ledger.barriers.iter_mut().skip(from) {
            if barrier.script == address {
                let at = barrier.offset;
                edits.replace_bytes(at..at, barrier.token.clone());
            }
            barrier.script = 0;
        }
    }

    // the barriers whose text reached the bundle, each with the events that follow it
    pub(super) fn cover(&self, text: &str) -> Cover {
        let ledger = &self.progress.ledger;
        let written =
            |barrier: &&Barrier| !barrier.undone && text.matches(&barrier.token).count() == 1;
        let written: BTreeMap<usize, &Barrier> = ledger
            .barriers
            .iter()
            .filter(written)
            .map(|barrier| (barrier.drain, barrier))
            .collect();
        let settings = self.settings();
        let mut spans = Vec::new();
        for (start, (touch, _)) in ledger.events.iter().enumerate() {
            let Touch::Drain(drain) = touch else {
                continue;
            };
            let Some(barrier) = written.get(drain) else {
                continue;
            };
            let rest = &ledger.events[start..];
            let end = rest
                .iter()
                .position(|(touch, _)| *touch == Touch::Rejoin(*drain));
            if let Some(end) = end {
                spans.push(Span {
                    drain: *drain,
                    events: start..start + end,
                    floor: self.floor(barrier, start, &settings),
                });
            }
        }
        Cover { spans }
    }

    fn settings(&self) -> Settings<'_> {
        let ledger = &self.progress.ledger;
        let mut settings = Settings::new();
        for (at, (touch, (kind, name))) in ledger.events.iter().enumerate() {
            if *touch == Touch::Define && *kind == Namespace::Option {
                let sense = ledger.senses.get(&at).copied();
                settings.entry(name.as_str()).or_default().push((at, sense));
            }
        }
        settings
    }

    // a unit run at a barrier meets the options set since it was queued, where the sources run
    // it with the options at its place and the queue with those startup leaves: an option set
    // between has to be left as it was set, so units queued before one that is not cannot run here
    fn floor(&self, barrier: &Barrier, start: usize, settings: &Settings) -> usize {
        let ledger = &self.progress.ledger;
        let later = |name: &str| {
            let set = settings.get(name).map_or(&[][..], Vec::as_slice);
            &set[set.partition_point(|(at, _)| *at < start)..]
        };
        let stands = |at: &usize| match ledger.events.get(*at) {
            Some((Touch::Define, (Namespace::Option, name))) if name != ANY => {
                let here = ledger.senses.get(at).copied();
                let same = |(_, sense): &(usize, Option<bool>)| here.is_some() && *sense == here;
                later(ANY).is_empty() && later(name).iter().all(same)
            }
            _ => false,
        };
        let unmet = barrier.options.iter().rev().find(|at| !stands(at));
        unmet.map_or(0, |at| at + 1)
    }

    // the events a `setopt` or `unsetopt` of plain names just recorded are told what they set
    pub(super) fn options_sensed(&mut self, command: &str, args: &[Word], began: usize) {
        let on = match Known::parse(command) {
            Some(Known::Setopt) => true,
            Some(Known::Unsetopt) => false,
            _ => return,
        };
        let state = &self.progress.state;
        let words: Option<Vec<Vec<String>>> =
            args.iter().map(|arg| expand::words(arg, state)).collect();
        let words: Vec<String> = words.into_iter().flatten().flatten().collect();
        if words.is_empty() || words.iter().any(|word| word.starts_with(['-', '+'])) {
            return;
        }
        let ledger = &mut self.progress.ledger;
        for word in &words {
            let (option, named) = option_sense(word);
            let event = (Touch::Define, (Namespace::Option, option));
            for at in began..ledger.events.len() {
                if ledger.events[at] == event {
                    ledger.senses.insert(at, on == named);
                }
            }
        }
    }

    // a barrier a queued unit relies on runs the units named for it; the rest leave no trace
    pub(super) fn settle_barriers(
        &mut self,
        mut text: String,
        runs: &BTreeMap<usize, String>,
    ) -> String {
        let barriers = std::mem::take(&mut self.progress.ledger.barriers);
        for barrier in &barriers {
            let call = match (runs.get(&barrier.drain), barrier.link) {
                (None, _) => String::new(),
                (Some(units), None) => format!("{CALL} {units} && :\n"),
                (Some(units), link) => format!("{CALL} {units}{}", joint(link)),
            };
            if !call.is_empty() {
                self.use_helper(DRAIN);
                self.drains(barrier);
            }
            text = text.replace(&barrier.token, &call);
        }
        self.progress.ledger.barriers = barriers;
        text
    }

    fn drains(&mut self, barrier: &Barrier) {
        if let Some(place) = barrier.place.clone() {
            let diagnostic = crate::diag::Diagnostic::RunsDeferred { place };
            self.progress.diagnostics.warn(diagnostic);
        }
    }
}

// `$_` in some spelling: the last word of the command before, which a call put in front changes
fn reads_last_word(text: &str) -> bool {
    let named = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices('_').any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + 1..].chars().next();
        before.is_some_and(|c| "${)#+=^~".contains(c)) && !after.is_some_and(named)
    })
}

fn joint(link: Option<Logic>) -> &'static str {
    match link {
        None => "\n",
        Some(Logic::And) => " && ",
        Some(Logic::Or) => " || ",
    }
}

fn marker() -> Key {
    (Namespace::Var, String::new())
}
