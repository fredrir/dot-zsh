use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::completions::Completions;
use super::constants::Constants;
use super::defer::Queued;
use super::ledger::{self, Ledger};
use super::regenerate::Generated;
use crate::diag::{self, Declined, Diagnostics, Redefinition};
use crate::eval::alias;
use crate::eval::state::State;

pub(super) struct Progress {
    pub state: State,
    pub ledger: Ledger,
    pub alias_exits: Vec<Vec<alias::Table>>,
    pub constants: Constants,
    pub diagnostics: Diagnostics,
    pub redefined: Vec<Redefinition>,
    pub origins: BTreeMap<String, String>,
    pub helpers: Vec<&'static str>,
    pub generated: Vec<Generated>,
    pub queued: Vec<Queued>,
    pub inlined: usize,
    pub folded: usize,
}

pub(super) struct Mark {
    state: State,
    ledger: (usize, usize, usize),
    alias_exits: usize,
    constants: usize,
    diagnostics: diag::Mark,
    redefined: usize,
    origins: BTreeMap<String, String>,
    helpers: usize,
    generated: usize,
    queued: usize,
    inlined: usize,
    folded: usize,
}

pub(super) struct AfterEnd {
    state: State,
    ledger: ledger::Mark,
}

pub(super) struct DeadArm {
    ledger: ledger::Mark,
    alias_exits: usize,
}

impl Progress {
    pub(super) fn new(state: State) -> Self {
        Self {
            state,
            ledger: Ledger::default(),
            alias_exits: Vec::new(),
            constants: Constants::default(),
            diagnostics: Diagnostics::default(),
            redefined: Vec::new(),
            origins: BTreeMap::new(),
            helpers: Vec::new(),
            generated: Vec::new(),
            queued: Vec::new(),
            inlined: 0,
            folded: 0,
        }
    }

    pub(super) fn mark(&self) -> Mark {
        let Self {
            state,
            ledger,
            alias_exits: _,
            constants,
            diagnostics,
            redefined,
            origins,
            helpers,
            generated,
            queued,
            inlined,
            folded,
        } = self;
        Mark {
            state: state.clone(),
            ledger: ledger.len(),
            alias_exits: self.exits(),
            constants: constants.len(),
            diagnostics: diagnostics.mark(),
            redefined: redefined.len(),
            origins: origins.clone(),
            helpers: helpers.len(),
            generated: generated.len(),
            queued: queued.len(),
            inlined: *inlined,
            folded: *folded,
        }
    }

    pub(super) fn rewind(&mut self, mark: Mark) {
        let Mark {
            state,
            ledger,
            alias_exits,
            constants,
            diagnostics,
            redefined,
            origins,
            helpers,
            generated,
            queued,
            inlined,
            folded,
        } = mark;
        self.state = state;
        self.ledger.truncate(ledger);
        self.truncate_exits(alias_exits);
        self.constants.truncate(constants);
        self.diagnostics.truncate(diagnostics);
        self.redefined.truncate(redefined);
        self.origins = origins;
        self.helpers.truncate(helpers);
        self.generated.truncate(generated);
        self.queued.truncate(queued);
        self.inlined = inlined;
        self.folded = folded;
    }

    pub(super) fn mark_after_end(&self) -> AfterEnd {
        AfterEnd {
            state: self.state.clone(),
            ledger: self.ledger.mark(),
        }
    }

    pub(super) fn rewind_after_end(&mut self, mark: AfterEnd) {
        self.state = mark.state;
        self.ledger.reset(mark.ledger);
    }

    pub(super) fn mark_dead_arm(&self) -> DeadArm {
        DeadArm {
            ledger: self.ledger.mark(),
            alias_exits: self.exits(),
        }
    }

    pub(super) fn rewind_dead_arm(&mut self, mark: DeadArm) {
        self.truncate_exits(mark.alias_exits);
        self.ledger.reset(mark.ledger);
    }

    fn exits(&self) -> usize {
        self.alias_exits.last().map_or(0, Vec::len)
    }

    fn truncate_exits(&mut self, len: usize) {
        if let Some(exits) = self.alias_exits.last_mut() {
            exits.truncate(len);
        }
    }
}

#[derive(Default)]
pub(super) struct Sticky {
    pub emulation_changed: bool,
    pub dependencies: Vec<PathBuf>,
    pub refusals: Vec<Declined>,
    pub alias_seen: alias::Seen,
    pub alias_notes: BTreeSet<(String, &'static str)>,
    pub alias_bodies: BTreeMap<String, Vec<Vec<String>>>,
    pub completions: Completions,
    pub queued_units: usize,
}
