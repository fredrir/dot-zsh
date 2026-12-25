use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::completions::Completions;
use super::constants::Constants;
use super::defer::Queued;
use super::exits::Exit;
use super::ledger::{self, Ledger};
use super::regenerate::Generated;
use crate::diag::{self, Declined, Diagnostics, Redefinition, Undeferred, Unexpanded};
use crate::eval::alias;
use crate::eval::state::State;
use crate::syntax::Word;

pub(super) struct Progress {
    pub state: State,
    pub ledger: Ledger,
    pub exits: Vec<Vec<Exit>>,
    pub alias_bodies: BTreeMap<String, Vec<Vec<Word>>>,
    pub origins: BTreeMap<String, String>,
    pub completions: Completions,
    pub alias_notes: BTreeSet<(String, Unexpanded)>,
    pub constants: Constants,
    pub diagnostics: Diagnostics,
    pub redefined: Vec<Redefinition>,
    pub refusals: Vec<Declined>,
    pub dependencies: Vec<PathBuf>,
    pub helpers: Vec<&'static str>,
    pub generated: Vec<Generated>,
    pub queued: Vec<Queued>,
    pub queued_units: usize,
    pub inlined: usize,
    pub folded: usize,
}

pub(super) struct Effects {
    state: State,
    ledger: ledger::Mark,
    exits: usize,
    alias_bodies: BTreeMap<String, Vec<Vec<Word>>>,
    origins: BTreeMap<String, String>,
    completions: Completions,
}

pub(super) struct Mark {
    effects: Effects,
    alias_notes: BTreeSet<(String, Unexpanded)>,
    constants: usize,
    diagnostics: diag::Mark,
    redefined: usize,
    refusals: usize,
    dependencies: usize,
    helpers: usize,
    generated: usize,
    queued: usize,
    queued_units: usize,
    inlined: usize,
    folded: usize,
}

impl Progress {
    pub(super) fn new(state: State, completions: Completions) -> Self {
        Self {
            state,
            ledger: Ledger::default(),
            exits: Vec::new(),
            alias_bodies: BTreeMap::new(),
            origins: BTreeMap::new(),
            completions,
            alias_notes: BTreeSet::new(),
            constants: Constants::default(),
            diagnostics: Diagnostics::default(),
            redefined: Vec::new(),
            refusals: Vec::new(),
            dependencies: Vec::new(),
            helpers: Vec::new(),
            generated: Vec::new(),
            queued: Vec::new(),
            queued_units: 0,
            inlined: 0,
            folded: 0,
        }
    }

    pub(super) fn effects(&self) -> Effects {
        Effects {
            state: self.state.clone(),
            ledger: self.ledger.mark(),
            exits: self.exits(),
            alias_bodies: self.alias_bodies.clone(),
            origins: self.origins.clone(),
            completions: self.completions.clone(),
        }
    }

    pub(super) fn undo_effects(&mut self, effects: Effects) {
        let Effects {
            state,
            ledger,
            exits,
            alias_bodies,
            origins,
            completions,
        } = effects;
        self.state = state;
        self.ledger.reset(ledger);
        self.truncate_exits(exits);
        self.alias_bodies = alias_bodies;
        self.origins = origins;
        self.completions = completions;
    }

    pub(super) fn mark(&self) -> Mark {
        let Self {
            state: _,
            ledger: _,
            exits: _,
            alias_bodies: _,
            origins: _,
            completions: _,
            alias_notes,
            constants,
            diagnostics,
            redefined,
            refusals,
            dependencies,
            helpers,
            generated,
            queued,
            queued_units,
            inlined,
            folded,
        } = self;
        Mark {
            effects: self.effects(),
            alias_notes: alias_notes.clone(),
            constants: constants.len(),
            diagnostics: diagnostics.mark(),
            redefined: redefined.len(),
            refusals: refusals.len(),
            dependencies: dependencies.len(),
            helpers: helpers.len(),
            generated: generated.len(),
            queued: queued.len(),
            queued_units: *queued_units,
            inlined: *inlined,
            folded: *folded,
        }
    }

    pub(super) fn rewind(&mut self, mark: Mark) {
        let Mark {
            effects,
            alias_notes,
            constants,
            diagnostics,
            redefined,
            refusals,
            dependencies,
            helpers,
            generated,
            queued,
            queued_units,
            inlined,
            folded,
        } = mark;
        self.undo_effects(effects);
        self.alias_notes = alias_notes;
        self.constants.truncate(constants);
        self.diagnostics.truncate(diagnostics);
        self.redefined.truncate(redefined);
        self.refusals.truncate(refusals);
        self.dependencies.truncate(dependencies);
        self.helpers.truncate(helpers);
        self.generated.truncate(generated);
        self.queued.truncate(queued);
        self.queued_units = queued_units;
        self.inlined = inlined;
        self.folded = folded;
    }

    fn exits(&self) -> usize {
        self.exits.last().map_or(0, Vec::len)
    }

    fn truncate_exits(&mut self, len: usize) {
        if let Some(exits) = self.exits.last_mut() {
            exits.truncate(len);
        }
    }
}

#[derive(Default)]
pub(super) struct Sticky {
    pub emulation_changed: bool,
    pub modules: BTreeMap<String, bool>,
    pub calls: Vec<String>,
    pub exit_traps: Vec<Vec<String>>,
    pub alias_seen: alias::Seen,
    pub regenerated: BTreeMap<PathBuf, String>,
    pub in_place: BTreeMap<(PathBuf, bool), Kept>,
    pub trims: BTreeMap<PathBuf, Trim>,
    pub recompile: bool,
    pub table_shown: bool,
    pub dumps: BTreeSet<crate::emit::compdump::Place>,
}

impl Sticky {
    // how many reasons the passes so far gave to compile the target again: each is recorded
    // once, a place by its name and the command table shown by its flag
    pub(super) fn recorded(&self) -> usize {
        let places = self.in_place.len() + self.trims.len() + self.regenerated.len();
        places + usize::from(self.table_shown)
    }
}

// the statements at the head of a compinit section an earlier pass found it had to leave in place
pub(super) struct Trim {
    pub lists: usize,
    pub reason: Undeferred,
}

// a unit an earlier pass over the target found it could not defer
pub(super) struct Kept {
    pub reason: Undeferred,
    pub settled: bool,
}
