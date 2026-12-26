//! Code run after the first prompt through the shipped helper `defer`: oh-my-zsh
//! plugins, `cached_eval` output, sourced files and oh-my-zsh's compinit
//! section, each wrapped in a function and queued at its original place.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Range, RangeInclusive};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::syntax::{Command, List, Simple, Word};
use glob::Pattern;

use super::barrier::Cover;
use super::ledger::{self, ANY, COMPDEF, COMPS, Key, Names, Namespace, Touch, Unit};
use super::rollback::{Kept, Trim};
use super::rules::{BUNDLED_DEFER, Helper, bundled_queue};
use super::{Compiler, Cx, Mode, ambient};
use crate::config;
use crate::diag::{Diagnostic, Error, Result, Undeferred};
use crate::integrations::autosuggest;
use crate::syntax::edits::Edits;
use crate::syntax::known::Known;
use crate::syntax::scan;
use crate::syntax::script::{self, Script};
use crate::syntax::walk::{self, local_option};

const PROMPT: &str = "[[ -o zle && ! -v ZSH_EXECUTION_STRING && ! -v ZSH_SCRIPT ]]";

// Where a deferred compinit stood: `fpath` is kept for it, and `compdef` queues. The call it
// queues goes to the end of the queue, behind the compinit, wherever it is made from, and the
// compinit takes the `compdef` that queues away however it ends: a queued call finds the real
// `compdef` or none, so it queues nothing more.
const QUEUE: &str = "typeset -ga @FPATH@=(\"${fpath[@]}\")\n\
compdef() {\n  local _defer_at _dot_zsh_defer_at\n  unset _defer_at _dot_zsh_defer_at\n  \
@DEFER@ \": __dz_defer; compdef ${(j: :)${(@q)@}}\"\n}\n";

const FPATH: &str = "local -a fpath=(\"${@FPATH@[@]}\")\nunset @FPATH@\n{\n";

const UNQUEUE: &str = "} always {\n\
[[ $functions[compdef] == *'defer \": __dz_defer; compdef '* ]] && unfunction compdef\n}\n";

#[derive(Debug, Default)]
pub(crate) struct Deferral {
    compinit: bool,
    plugins: Vec<Pattern>,
    evals: Vec<Pattern>,
    files: Vec<Pattern>,
}

impl Deferral {
    pub(crate) fn new(config: &config::Defer, paths: &config::Paths) -> Result<Self> {
        let patterns = |values: &[String], paths: Option<&config::Paths>| {
            values
                .iter()
                .map(|value| {
                    let value = match paths {
                        Some(paths) => paths.pattern(value)?,
                        None => value.clone(),
                    };
                    Pattern::new(&value).map_err(|source| Error::DeferPattern {
                        pattern: value,
                        source,
                    })
                })
                .collect::<Result<Vec<_>>>()
        };
        Ok(Self {
            compinit: config.compinit,
            plugins: patterns(&config.plugins, None)?,
            evals: patterns(&config.evals, None)?,
            files: patterns(&config.files, Some(paths))?,
        })
    }

    pub(super) fn plugin(&self, relative: &str) -> bool {
        relative
            .strip_prefix("plugins/")
            .and_then(|rest| rest.split('/').next())
            .is_some_and(|name| self.plugins.iter().any(|pattern| pattern.matches(name)))
    }

    pub(super) fn eval(&self, name: &str) -> bool {
        self.evals.iter().any(|pattern| pattern.matches(name))
    }

    pub(super) fn file(&self, path: &Path) -> bool {
        self.files.iter().any(|pattern| pattern.matches_path(path))
    }
}

#[derive(Debug)]
pub(super) struct Queued {
    path: PathBuf,
    token: String,
    code: Option<usize>,
    original: String,
}

// for each barrier a queued unit relies on, the units it runs
type Drained = BTreeMap<usize, BTreeSet<usize>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Window {
    pub lists: Range<usize>,
    pub lines: RangeInclusive<usize>,
}

// the names a compinit section had touched before each of its statements
#[derive(Debug, Default)]
pub(super) struct Parts {
    depth: usize,
    before: Vec<(usize, Names)>,
}

impl Parts {
    // the statements a shorter section could begin at: it still has to call compinit
    pub(super) fn upto_compinit(self, lists: &[List]) -> Vec<(usize, Names)> {
        let calls = |list: &List| calls_compinit(std::slice::from_ref(list));
        let last = lists.iter().position(calls).unwrap_or(0);
        let begins = |(list, _): &(usize, Names)| (1..=last).contains(list);
        self.before.into_iter().filter(begins).collect()
    }
}

impl Compiler {
    pub(super) fn deferred(
        &mut self,
        wanted: bool,
        place: &Path,
        cx: &Cx,
        inline: impl FnOnce(&mut Self, &Cx) -> Option<String>,
    ) -> Option<String> {
        if !(wanted && self.may_defer(cx) && self.selected(place, false)) {
            return inline(self, cx);
        }
        let (text, names) = self.collect_unit(cx, inline);
        let Some(text) = text else {
            self.record_in_place(&names);
            return None;
        };
        let (reason, compinit) =
            script::parse(&text).map_or((Some(Undeferred::Unparsed), false), |program| {
                let first = program.lists.first().is_some_and(walk::reads_status);
                let reason = hazard(&program.lists)
                    .or_else(|| first.then(|| Undeferred::Reads("$?".to_string())))
                    .or_else(|| scope_hazard(&names, &program.lists))
                    .or_else(|| self.wrapper_hazard(&names, &text));
                (reason, calls_compinit(&program.lists))
            });
        if let Some(reason) = reason.or_else(|| self.progress.ledger.spoiled.take()) {
            self.refuse(place, false, reason, false);
            self.record_in_place(&names);
            return Some(text);
        }
        let (head, tail) = self.wrapper(&text, compinit, false, place, names);
        Some(format!("{head}{text}{tail}"))
    }

    // a unit an earlier pass kept in place is compiled as code no one selected
    fn selected(&mut self, place: &Path, window: bool) -> bool {
        let kept = self.sticky.in_place.get(&(place.to_path_buf(), window));
        let Some(Kept { reason, settled }) = kept else {
            return true;
        };
        if !settled {
            self.kept_in_place(place, reason.clone());
        }
        false
    }

    // what was compiled as a unit differs from the same code compiled in place, so the target is
    // compiled again: once for a place, which is no unit from then on
    fn refuse(&mut self, place: &Path, window: bool, reason: Undeferred, settled: bool) {
        let entry = self.sticky.in_place.entry((place.to_path_buf(), window));
        if let Entry::Vacant(place) = entry {
            place.insert(Kept { reason, settled });
            self.sticky.recompile = true;
        }
    }

    pub(super) fn nest_parts(&mut self, deeper: bool) {
        if let Some(parts) = &mut self.parts {
            parts.depth = match deeper {
                true => parts.depth + 1,
                false => parts.depth.saturating_sub(1),
            };
        }
    }

    // A statement of a list begins: a compinit section notes what it has touched so far, as
    // where a shorter one could begin. The statements a guard is written around are compiled
    // at its first, so the section cannot be `cut` at a later one of them.
    pub(super) fn segment_begins(
        &mut self,
        before: usize,
        lists: &[List],
        start: usize,
        cut: bool,
    ) -> usize {
        let cuts = |parts: &&mut Parts| cut && parts.depth == 1;
        if let Some(parts) = self.parts.as_mut().filter(cuts) {
            let names = self.progress.ledger.collecting().cloned();
            parts.before.push((start, names.unwrap_or_default()));
        }
        self.status_read(before, lists.get(start))
    }

    // the statements of a loop the build writes out follow one another as those of a list do
    pub(super) fn statement_begins(&mut self, before: usize, simple: &Simple) -> usize {
        let list = List::of(Command::Simple(simple.clone()));
        self.status_read(before, Some(&list))
    }

    // a statement reads the status when its words do, or when it calls a function that reads
    // it before it runs anything
    fn reads_status(&self, list: &List) -> bool {
        let called = || {
            let words = walk::command_words(walk::sole_simple(list)?);
            let name = words.first()?;
            let helper = Helper::parse(name).is_some_and(|helper| self.helper_matches(helper));
            self.callable(name).filter(|_| !helper)
        };
        let first = |body: Rc<[List]>| body.first().is_some_and(walk::reads_status);
        walk::reads_status(list) || called().is_some_and(first)
    }

    // a queued unit leaves the status of queueing it, not of its last command
    fn status_read(&mut self, before: usize, next: Option<&List>) -> usize {
        let units = self.progress.ledger.units.len();
        if units == before || !next.is_some_and(|next| self.reads_status(next)) {
            return units;
        }
        let created: Vec<(PathBuf, bool)> = self.progress.ledger.units[before..]
            .iter()
            .map(|unit| (unit.place.clone(), unit.window))
            .collect();
        for (place, window) in created {
            self.refuse(&place, window, Undeferred::StatusRead, false);
        }
        units
    }

    pub(super) fn units_refused(&mut self, text: &str) -> bool {
        let units = std::mem::take(&mut self.progress.ledger.units);
        let (kept, _, cover) = self.settled(&units, text);
        let shortened = self.shortened(&units, &kept, &cover);
        let kept = match shortened.is_empty() {
            true => kept,
            false => self.kept(&units, &cover, &shortened),
        };
        for (index, unit) in units.iter().enumerate().filter(|(index, _)| kept[*index]) {
            if let Some(reason) = self.reason(&units, &kept, index, &cover) {
                self.refuse(&unit.place, unit.window, reason, true);
            }
        }
        self.progress.ledger.units = units;
        std::mem::take(&mut self.sticky.recompile)
    }

    // Why the unit stays in place, by the first reason with a name. A reason that stands with
    // the unit queued comes first: one that only follows from a unit this one keeps in place
    // tells less.
    fn reason(
        &self,
        units: &[Unit],
        kept: &[bool],
        index: usize,
        cover: &Cover,
    ) -> Option<Undeferred> {
        let first = |others: &[bool]| {
            let conflicts = self.conflicts(units, others, &units[index], cover);
            let named = conflicts.iter().position(|reason| !unknown_names(reason));
            conflicts.get(named.unwrap_or(0)).cloned()
        };
        let mut others = kept.to_vec();
        others[index] = false;
        first(&self.kept(units, cover, &[index])).or_else(|| first(&others))
    }

    // the compinit sections to queue from a later statement on the next pass, where they would
    // stay in place whole: the units after them are then judged with the section queued
    fn shortened(&mut self, units: &[Unit], kept: &[bool], cover: &Cover) -> Vec<usize> {
        let mut shortened = Vec::new();
        for (index, unit) in units.iter().enumerate().filter(|(index, _)| kept[*index]) {
            let tried = self.sticky.trims.contains_key(&unit.place);
            let others = match tried || unit.parts.is_empty() {
                true => continue,
                false => self.kept(units, cover, &[index]),
            };
            let lists = self.shorter(units, &others, unit, cover);
            let reason = self.reason(units, kept, index, cover);
            if let Some((lists, reason)) = lists.zip(reason) {
                let trim = Trim { lists, reason };
                self.sticky.trims.insert(unit.place.clone(), trim);
                self.sticky.recompile = true;
                shortened.push(index);
            }
        }
        shortened
    }

    // the first statement a compinit section can be queued from, when what keeps it in place is
    // in the statements before: a guess from where each name is first touched, which the pass
    // that compiles the shorter section checks as it checks any unit
    fn shorter(&self, units: &[Unit], kept: &[bool], unit: &Unit, cover: &Cover) -> Option<usize> {
        unit.parts.iter().find_map(|(lists, before)| {
            let rest = Unit {
                head: String::new(),
                tail: String::new(),
                place: unit.place.clone(),
                window: unit.window,
                names: unit.names.since(before),
                after: unit.after,
                parts: Vec::new(),
                compinit: unit.compinit,
                compdefs: unit.compdefs,
            };
            let free = self.conflicts(units, kept, &rest, cover).is_empty();
            free.then_some(*lists)
        })
    }

    pub(super) fn note_refused(&mut self) {
        let settled: Vec<(PathBuf, Undeferred)> = self
            .sticky
            .in_place
            .iter()
            .filter(|(_, kept)| kept.settled)
            .map(|((place, _), kept)| (place.clone(), kept.reason.clone()))
            .collect();
        for (place, reason) in settled {
            self.kept_in_place(&place, reason);
        }
    }

    // the units that stay in place, `queued` taken as not among them
    fn kept(&self, units: &[Unit], cover: &Cover, queued: &[usize]) -> Vec<bool> {
        let mut kept = vec![false; units.len()];
        let mut changed = true;
        while changed {
            changed = false;
            for (index, unit) in units.iter().enumerate() {
                let settled = kept[index] || queued.contains(&index);
                if !settled && !self.conflicts(units, &kept, unit, cover).is_empty() {
                    kept[index] = true;
                    changed = true;
                }
            }
        }
        kept
    }

    // the units that stay in place, and what each barrier a queued unit relies on has to run
    fn settled(&self, units: &[Unit], text: &str) -> (Vec<bool>, Drained, Cover) {
        let cover = self.cover(text);
        let kept = self.kept(units, &cover, &[]);
        let drained = self.drained(units, &kept, &cover);
        (kept, drained, cover)
    }

    // a barrier runs the units that rely on it, and each unit queued before one of them that
    // would not come out the same run after it
    fn drained(&self, units: &[Unit], kept: &[bool], cover: &Cover) -> Drained {
        let mut drained = Drained::new();
        for (index, unit) in units.iter().enumerate().filter(|(index, _)| !kept[*index]) {
            let clashes = self.clashes(units, kept, unit, cover);
            for drain in clashes.into_iter().filter_map(|(_, drain)| drain) {
                drained.entry(drain).or_default().insert(index);
            }
        }
        for (drain, set) in &mut drained {
            let Some(start) = cover.start(*drain) else {
                continue;
            };
            while let Some(index) = self.overtaken(units, kept, set, start) {
                set.insert(index);
            }
        }
        drained
    }

    // a queued unit a barrier would leave behind a unit it runs, or behind a `compdef` that
    // follows the compinit unit it runs, where the sources run it first and the order shows:
    // such a `compdef` runs with the barrier when it was queued and where it stands after it
    fn overtaken(
        &self,
        units: &[Unit],
        kept: &[bool],
        set: &BTreeSet<usize>,
        start: usize,
    ) -> Option<usize> {
        let ledger = &self.progress.ledger;
        let collide = |unit: &Unit, other: &Unit| {
            let mut touches = other.names.touches();
            touches.any(|(touch, key)| unit.names.conflict(touch, key).is_some())
        };
        let compdefs = |range: Range<usize>| {
            let events = ledger.events.get(range).unwrap_or_default().iter();
            events.filter_map(move |(touch, key)| match touch {
                Touch::Queued(_) => Some((Touch::Define, key)),
                Touch::Asked(_) => Some((Touch::Call, key)),
                _ => None,
            })
        };
        let left = |index: &usize| !kept[*index] && !set.contains(index);
        (0..units.len()).filter(left).find(|index| {
            let unit = &units[*index];
            if unit.after > start {
                return false;
            }
            let run = set.iter().map(|other| &units[*other]);
            let mut later = run.clone().filter(|other| other.after > unit.after);
            let runs_compinit = run.clone().any(|other| other.compinit);
            let queued = runs_compinit
                && compdefs(unit.after..ledger.events.len())
                    .any(|(touch, key)| unit.names.conflict(touch, key).is_some());
            let stays = unit.compinit
                && run.clone().any(|other| {
                    compdefs(unit.after..other.after)
                        .any(|(touch, key)| other.names.conflict(touch, key).is_some())
                });
            later.any(|other| collide(unit, other)) || queued || stays
        })
    }

    pub(super) fn queue_source(
        &mut self,
        args: &[Word],
        code: Option<usize>,
        rewrite: bool,
        cx: &Cx,
    ) -> Option<String> {
        let [source, file] = args else {
            return None;
        };
        let top_level = cx.mode != Mode::Function && !self.progress.state.in_function();
        let open = !cx.scope.dead && cx.scope.loops == 0 && !cx.scope.deferral_suspended;
        if Known::parse(source.text()) != Some(Known::Source)
            || !rewrite
            || cx.analysis
            || !top_level
            || !open
            || !self.helper_matches(Helper::Defer)
        {
            return None;
        }
        let path = self.source_path(file)?;
        if !self.sourceable(&path) {
            return None;
        }
        let token = format!(": __dz_queued_{}\n", self.progress.queued.len() + 1);
        self.progress.queued.push(Queued {
            path,
            token: token.clone(),
            code,
            original: format!("defer {} {}\n", source.text(), file.text()),
        });
        Some(token)
    }

    pub(super) fn compile_queued(&mut self, mut text: String, cx: &Cx) -> String {
        for (index, queued) in std::mem::take(&mut self.progress.queued)
            .into_iter()
            .enumerate()
        {
            let bind = self.progress.origins.get(autosuggest::BIND).cloned();
            let (compiled, names) = self.collect_unit(cx, |this, cx| {
                this.inline_file(&queued.path, Mode::Function, true, cx)
            });
            let spoiled = self.progress.ledger.spoiled.take().is_some();
            let compiled = compiled.filter(|_| !spoiled);
            self.compiled_queued(queued.code, compiled.is_some().then_some(names));
            let binds = self
                .progress
                .origins
                .get(autosuggest::BIND)
                .is_some_and(|location| {
                    Some(location) != bind.as_ref()
                        && Path::new(location.rsplit_once(':').map_or("", |(file, _)| file))
                            == queued.path
                });
            let replacement = match compiled {
                Some(body) => {
                    self.progress.queued_units += 1;
                    let name = format!("__dz_queued_{}", index + 1);
                    let newline = if body.ends_with('\n') { "" } else { "\n" };
                    let binding = if binds { autosuggest::PLACEHOLDER } else { "" };
                    format!(
                        "{name}() {{\n{body}{newline}{binding}}}\ndefer '{name}; unfunction {name}'\n"
                    )
                }
                None => queued.original,
            };
            text = text.replacen(&queued.token, &replacement, 1);
        }
        text
    }

    fn may_defer(&mut self, cx: &Cx) -> bool {
        if cx.analysis
            || cx.scope.dead
            || cx.mode == Mode::Function
            || self.progress.state.in_function()
            || cx.scope.deferral_suspended
        {
            return false;
        }
        self.defer_ok()
    }

    fn wrapper(
        &mut self,
        body: &str,
        compinit: bool,
        window: bool,
        place: &Path,
        mut names: Names,
    ) -> (String, String) {
        let number = self.progress.ledger.units.len() + 1;
        let name = format!("__dz_defer_{number}");
        let newline = if body.is_empty() || body.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let defer = self.defer_command();
        let (fpath, unqueue, queue, completions) = if compinit {
            self.progress.ledger.compinit = Some(number - 1);
            names.defined.insert((Namespace::Var, COMPS.to_string()));
            names.forget_read("fpath");
            self.progress.ledger.stand_in();
            let kept = format!("__dz_fpath_{number}");
            let queue = QUEUE.replace("@DEFER@", defer).replace("@FPATH@", &kept);
            let fpath = FPATH.replace("@FPATH@", &kept);
            (fpath, UNQUEUE, queue, self.progress.completions.place())
        } else {
            (String::new(), "", String::new(), String::new())
        };
        let used = |(touch, key): (Touch, &Key)| uses_compdef(touch, key);
        let compdefs = names_word(body, COMPDEF) || names.touches().any(used);
        names.go_by_ambient();
        let head = format!("{name}() {{\n{fpath}");
        let tail = format!(
            "{newline}{unqueue}}}\n{queue}if {PROMPT}; then\n  {defer} '{name}; unfunction {name}'\nelse\n  {name}; unfunction {name}\nfi\n"
        );
        self.progress.ledger.units.push(Unit {
            head: head.clone(),
            tail: tail.clone(),
            place: place.to_path_buf(),
            window,
            names,
            after: self.progress.ledger.events.len(),
            parts: Vec::new(),
            compinit,
            compdefs,
        });
        (completions + &head, tail)
    }

    // a completion script left to compinit is set where the compinit section runs
    // the statement has to run on every path: bound at the compinit, the script is bound on all
    pub(super) fn bound_by_compinit(&mut self, script: &Script, cx: &Cx) -> bool {
        if !self.on_every_path(cx) {
            return false;
        }
        let Some((commands, functions)) = self.progress.completions.binds(script) else {
            return false;
        };
        let completions = commands
            .into_iter()
            .map(|command| (Namespace::Completion, command));
        let functions = functions
            .into_iter()
            .map(|function| (Namespace::Function, function));
        self.progress
            .ledger
            .bind_at_compinit(completions.chain(functions).collect())
    }

    // a unit kept by code the build cannot read is told by the note on that code
    fn kept_in_place(&mut self, place: &Path, reason: Undeferred) {
        let follows = unknown_names(&reason) && self.progress.diagnostics.unknown_after() > 0;
        if follows || reason == Undeferred::Unread {
            return;
        }
        let own = self.inputs.owns(place);
        let diagnostic = Diagnostic::NotDeferred {
            place: place.to_path_buf(),
            reason,
        };
        self.progress.diagnostics.push(diagnostic, own);
    }

    fn conflicts(
        &self,
        units: &[Unit],
        kept: &[bool],
        unit: &Unit,
        cover: &Cover,
    ) -> Vec<Undeferred> {
        let clashes = self.clashes(units, kept, unit, cover);
        let open = clashes.into_iter().filter(|(_, drain)| drain.is_none());
        open.map(|(reason, _)| reason).collect()
    }

    // what a queued unit would run after where the sources run it before, each with the barrier that runs the unit first
    fn clashes(
        &self,
        units: &[Unit],
        kept: &[bool],
        unit: &Unit,
        cover: &Cover,
    ) -> Vec<(Undeferred, Option<usize>)> {
        let queued = unit.after;
        let drained = |compinit: usize| cover.between(units[compinit].after, queued);
        let mut clashes = Vec::new();
        let events = &self.progress.ledger.events;
        let compdef = (Namespace::Function, COMPDEF.to_string());
        for (at, (touch, key)) in events.iter().enumerate().skip(queued) {
            let touch = match touch {
                Touch::Queued(compinit) if !kept[*compinit] && !drained(*compinit) => continue,
                Touch::Queued(_) => Touch::Define,
                Touch::Asked(compinit) if !kept[*compinit] && !drained(*compinit) => continue,
                Touch::Asked(_) => Touch::Call,
                Touch::Undone | Touch::Code(_) | Touch::Drain(_) | Touch::Rejoin(_) => continue,
                touch => *touch,
            };
            let defined = touch == Touch::Define && *key == compdef;
            let met = || (unit.compdefs && defined).then(stood_in);
            let ran_by = || {
                let changed = self.progress.ledger.changes_how_code_runs(at);
                changed.then(|| Undeferred::ChangedLater {
                    kind: key.0.name(),
                    name: key.1.clone(),
                })
            };
            let conflict = unit.names.conflict(touch, key);
            if let Some(reason) = conflict.or_else(met).or_else(ran_by) {
                clashes.push((reason, cover.before(queued, at)));
            }
        }
        let later = |(other, kept): &(&Unit, &bool)| **kept && other.after > queued;
        for (other, _) in units.iter().zip(kept).filter(later) {
            let reasons = other.names.touches();
            let reasons = reasons.filter_map(|(touch, key)| unit.names.conflict(touch, key));
            let drain = cover.before_unit(queued, other.after);
            clashes.extend(reasons.map(|reason| (reason, drain)));
        }
        let queued_before = events[..queued]
            .iter()
            .filter_map(|(touch, _)| match touch {
                Touch::Code(index) => Some(self.queued_touches(*index)),
                _ => None,
            });
        for (touch, key) in queued_before.flatten() {
            let conflict = unit.names.conflict(touch, &key);
            let queues = || (unit.compinit && uses_compdef(touch, &key)).then(stood_in);
            clashes.extend(conflict.or_else(queues).map(|reason| (reason, None)));
        }
        clashes
    }

    pub(super) fn settle_deferral(&mut self, mut text: String) -> (String, usize) {
        let units = std::mem::take(&mut self.progress.ledger.units);
        let (kept, drained, cover) = self.settled(&units, &text);
        let named = |set: &BTreeSet<usize>| {
            let numbers = set.iter().map(|unit| (unit + 1).to_string());
            let compinit = set.iter().any(|unit| units[*unit].compinit);
            let compdefs = compinit.then(|| "+".to_string());
            numbers.chain(compdefs).collect::<Vec<_>>().join(" ")
        };
        let runs = drained.iter().map(|(drain, set)| (*drain, named(set)));
        text = self.settle_barriers(text, &runs.collect());
        for (unit, _) in units.iter().zip(&kept).filter(|(_, kept)| **kept) {
            let conflicts = self.conflicts(&units, &kept, unit, &cover);
            let named = conflicts.iter().position(|reason| !unknown_names(reason));
            if let Some(reason) = conflicts.get(named.unwrap_or(0)) {
                self.kept_in_place(&unit.place, reason.clone());
            }
        }
        for (unit, kept) in units.iter().zip(&kept) {
            if *kept {
                text = text.replacen(&unit.head, "", 1).replacen(&unit.tail, "", 1);
            }
        }
        let bundled = format!("  {BUNDLED_DEFER} '");
        if units
            .iter()
            .zip(&kept)
            .any(|(unit, kept)| !kept && unit.tail.contains(&bundled))
        {
            self.use_helper(bundled_queue());
        }
        let deferred = kept.iter().filter(|kept| !**kept).count() + self.progress.queued_units;
        (text, deferred)
    }

    pub(super) fn compinit_window(&mut self, script: &Script, cx: &Cx) -> Option<Window> {
        let origin = cx.origin?;
        if !self.inputs.deferral().compinit
            || origin.file_name().is_none_or(|name| name != "oh-my-zsh.sh")
            || !self.may_defer(cx)
            || !self.selected(origin, true)
        {
            return None;
        }
        let trim = self.sticky.trims.get(origin);
        let trimmed = trim.and_then(|trim| section(script, trim.lists).ok().zip(Some(trim)));
        let ((range, lines), trim) = match trimmed {
            Some((section, trim)) => (section, Some(trim.reason.clone())),
            None => match section(script, 0) {
                Ok(section) => (section, None),
                Err(reason) => {
                    self.kept_in_place(origin, reason);
                    return None;
                }
            },
        };
        if let Some(reason) = trim {
            let diagnostic = Diagnostic::DeferredFrom {
                place: origin.to_path_buf(),
                reason,
                line: *lines.start(),
            };
            let own = self.inputs.owns(origin);
            self.report(diagnostic, own);
        }
        Some(Window {
            lists: range,
            lines,
        })
    }

    pub(super) fn wrap_window(
        &mut self,
        script: &Script,
        window: &Window,
        edits: &mut Edits,
        origin: &Path,
        names: Names,
        parts: Vec<(usize, Names)>,
    ) {
        let bytes = script.byte_range(&window.lines);
        let text = edits.render_within(script, bytes.clone());
        let reason = match script::parse(&text) {
            Ok(program) => hazard(&program.lists)
                .or_else(|| names_zero(&text))
                .or_else(|| scope_hazard(&names, &program.lists))
                .or_else(|| self.wrapper_hazard(&names, &text)),
            Err(_) => Some(Undeferred::SectionUnparsed),
        };
        if let Some(reason) = reason.or_else(|| self.progress.ledger.spoiled.take()) {
            self.refuse(origin, true, reason, false);
            self.record_in_place(&names);
            return;
        }
        let (head, tail) = self.wrapper(&text, true, true, origin, names);
        if let Some(unit) = self.progress.ledger.units.last_mut() {
            unit.parts = parts;
        }
        edits.replace_bytes(bytes.start..bytes.start, head);
        edits.replace_bytes(bytes.end..bytes.end, tail);
    }
}

// what queued code can tell of running later, from a function, with zle between it and the
// terminal
const WRAPPED: &[&str] = &[
    "BUFFER",
    "CONTEXT",
    "KEYS_QUEUED_COUNT",
    "LINENO",
    "PENDING",
    "WIDGET",
    "ZLE_STATE",
    "ZSH_EVAL_CONTEXT",
    "_defer_queue",
    "_dot_zsh_defer_queue",
    "funcfiletrace",
    "funcsourcetrace",
    "funcstack",
    "functrace",
    "zsh_eval_context",
];

// the settings the build has an account of; any other is a builtin it has none of
const ACCOUNTED: &[&str] = &["umask", "limits", "builtins"];

const TERMINAL_TESTS: &[&str] = &["[[ -t ", "[ -t ", "test -t ", "! -t ", "&& -t ", "|| -t "];

impl Compiler {
    // A unit runs later, in a function, from a zle handler. It stays in place when it sets what
    // every later statement may go by, when it can tell the function or the handler from the
    // file it stood in, and when its assignments would warn of new globals.
    fn wrapper_hazard(&self, names: &Names, text: &str) -> Option<Undeferred> {
        let ambient = names
            .sets_ambient()
            .map(|(kind, name)| match (kind, name.as_str()) {
                (Namespace::Var, "PWD") => Undeferred::Changes("the directory".to_string()),
                (Namespace::Setting, name) if !ACCOUNTED.contains(&name) => {
                    Undeferred::Unaccounted(name.to_string())
                }
                (_, name) => Undeferred::Changes(name.to_string()),
            });
        let option = names.options_set().find(|name| ambient::runs_by(name));
        let option = option.map(|name| Undeferred::Changes(format!("option {name}")));
        let told = |name: &&str| *name != "funcstack" || !only_caller_tests(text);
        let read = WRAPPED.iter().filter(|name| told(name));
        let read = read.clone().find(|name| names.reads(Namespace::Var, name));
        let read = read.map(|name| Undeferred::Reads((*name).to_string()));
        let monitor = names.reads(Namespace::Option, "monitor") || reads_flags(text);
        let terminal = names_word(text, "tty")
            || names_word(text, "stty")
            || TERMINAL_TESTS.iter().any(|test| text.contains(test));
        let pushes = text.contains("print -z") || text.contains("print -s");
        let prompted = prompt_escape(text).map(Undeferred::Reads);
        let warns = self.progress.ledger.warns_of_globals();
        ambient
            .or(option)
            .or(read)
            .or_else(|| monitor.then(|| Undeferred::Reads("option monitor".to_string())))
            .or_else(|| {
                names
                    .defines(Namespace::Var, "argv")
                    .then_some(Undeferred::Positional)
            })
            .or_else(|| {
                names
                    .defines(Namespace::Function, "TRAPEXIT")
                    .then_some(Undeferred::ExitTrap)
            })
            .or_else(|| terminal.then_some(Undeferred::Terminal))
            .or_else(|| pushes.then(|| Undeferred::Unaccounted("print -z or -s".to_string())))
            .or(prompted)
            .or_else(|| warns.then_some(Undeferred::WarnsOfGlobals))
    }
}

// What a unit expands as a prompt and that tells where code runs: an escape for the line, the
// function or the depth, or text that is not written where it is expanded.
fn prompt_escape(text: &str) -> Option<String> {
    let told = |text: &str| {
        let after = text.match_indices('%').map(|(at, _)| &text[at + 1..]);
        let mut escapes = after.filter_map(|rest| {
            let escape = rest.trim_start_matches(char::is_numeric).chars().next();
            escape.filter(|c| "iINe_^".contains(*c))
        });
        escapes.next().map(|escape| format!("%{escape}"))
    };
    let flagged = text.match_indices("${(").filter_map(|(at, _)| {
        let (flags, rest) = text[at + 3..].split_once(')')?;
        flags.contains('%').then_some(rest)
    });
    let mut flagged = flagged.map(|rest| match rest.strip_prefix(":-") {
        Some(written) => told(&written[..written.find('}').unwrap_or(written.len())]),
        None => Some("a prompt not written where it is expanded".to_string()),
    });
    let as_prompt = |word: &str| word.starts_with('-') && word.contains('P');
    let mut printed = text
        .lines()
        .filter(|line| names_word(line, "print") && line.split_whitespace().any(as_prompt));
    flagged
        .find_map(|escape| escape)
        .or_else(|| printed.find_map(told))
}

fn scope_hazard(names: &Names, lists: &[List]) -> Option<Undeferred> {
    if names.defines_var("precmd_functions") {
        return Some(Undeferred::PrecmdHook);
    }
    (names.defines_var("fpath") && calls_compinit(lists)).then_some(Undeferred::FpathWithCompinit)
}

// the compinit section without its first `skipped` statements, and the lines it owns
fn section(
    script: &Script,
    skipped: usize,
) -> std::result::Result<(Range<usize>, RangeInclusive<usize>), Undeferred> {
    let lists = &script.program.lists;
    let shorter = |range: Range<usize>| range.start + skipped..range.end;
    let range = window_lists(lists)
        .map(shorter)
        .filter(|range| range.start < range.end && calls_compinit(&lists[range.clone()]))
        .ok_or(Undeferred::NoCompinitSection)?;
    if walk::file_returns(&lists[range.clone()]) != Some(0) {
        return Err(Undeferred::CompinitReturn);
    }
    let lines = owned_lines(script, &range).ok_or(Undeferred::CompinitSharesLines)?;
    Ok((range, lines))
}

// Whether the text has the word. Code that names `compdef` may run it or ask whether it is
// there: where later startup code defines `compdef`, it has to run before that, as in the sources
fn names_word(text: &str, word: &str) -> bool {
    let named = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    text.match_indices(word).any(|(at, word)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(named) && !after.is_some_and(named)
    })
}

// code queued before a deferred compinit that binds a completion or asks for `compdef` would
// get the one that queues, where the sources have run compinit by then
fn uses_compdef(touch: Touch, (kind, name): &Key) -> bool {
    match kind {
        Namespace::Completion => touch == Touch::Define,
        Namespace::Function => name == COMPDEF || name == ANY,
        _ => false,
    }
}

fn stood_in() -> Undeferred {
    Undeferred::ChangedLater {
        kind: Namespace::Function.name(),
        name: COMPDEF.to_string(),
    }
}

fn window_lists(lists: &[List]) -> Option<Range<usize>> {
    let end = lists.iter().position(|list| {
        matches!(walk::sole(list), Some(Command::Function(node))
            if node.names.iter().any(|name| name.text() == "_omz_source"))
    })?;
    let start = lists[..end]
        .iter()
        .rposition(|list| ledger::assigns(std::slice::from_ref(list), "ZSH_COMPDUMP"))?
        + 1;
    (start < end).then_some(start..end)
}

fn owned_lines(script: &Script, range: &Range<usize>) -> Option<RangeInclusive<usize>> {
    let mut index = 0;
    let mut first = None;
    let mut last = None;
    for segment in script.segments(&script.program.lists) {
        let covered = segment
            .as_ref()
            .map_or(index..index + 1, |segment| segment.lists.clone());
        let inside = range.start <= covered.start && covered.end <= range.end;
        let straddles = covered.start < range.end && range.start < covered.end && !inside;
        if straddles || (inside && segment.is_none()) {
            return None;
        }
        if let Some(segment) = segment.filter(|_| inside) {
            first.get_or_insert(*segment.lines.start());
            last = Some(*segment.lines.end());
        }
        index = covered.end;
    }
    Some(first?..=last?)
}

fn hazard(lists: &[List]) -> Option<Undeferred> {
    let visits = walk::commands(lists);
    visits.into_iter().find_map(|(depth, visit)| {
        let Command::Simple(simple) = visit else {
            return None;
        };
        let words = walk::command_words(simple);
        let (name, args) = words.split_first()?;
        let flags: String = args
            .iter()
            .filter(|arg| arg.starts_with(['-', '+']))
            .flat_map(|arg| arg.chars().skip(1))
            .collect();
        let named = args.iter().any(|arg| !arg.starts_with(['-', '+']));
        match Known::parse(name) {
            Some(Known::Local) => Some(Undeferred::Local),
            Some(
                Known::Typeset | Known::Declare | Known::Readonly | Known::Integer | Known::Float,
            ) if named && !flags.contains(['g', 'f', 'p']) => Some(Undeferred::Declaration),
            Some(Known::Trap) if named => Some(Undeferred::Trap),
            Some(Known::Emulate) if flags.contains('L') => Some(Undeferred::LocalOptions),
            Some(Known::Emulate) if args.iter().any(|arg| arg == "-c") => {
                Some(Undeferred::Emulates)
            }
            Some(Known::Setopt | Known::Unsetopt) if args.iter().any(|arg| local_option(arg)) => {
                Some(Undeferred::LocalOptions)
            }
            Some(Known::Return) => Some(Undeferred::Return),
            Some(Known::Zle) if args.is_empty() => Some(Undeferred::Reads("zle".to_string())),
            Some(Known::Set) if args.iter().any(|arg| arg == "--") || positional(args) => {
                Some(Undeferred::Positional)
            }
            _ if name == "shift" && args.iter().all(|arg| arg.parse::<usize>().is_ok()) => {
                Some(Undeferred::Positional)
            }
            _ if walk::ends_shell(simple) => Some(Undeferred::EndsShell),
            Some(Known::Break | Known::Continue) if depth == 0 => Some(Undeferred::LoopControl),
            _ => None,
        }
    })
}

// A completion script asks whether it was called as its function: `$funcstack[1]` beside the
// function's name. Queued code is called from none a file would name, so the answer stands.
fn only_caller_tests(text: &str) -> bool {
    let plain = |name: &str| {
        let name = name.trim_matches(['"', '\'']);
        !name.is_empty()
            && !name.starts_with("__dz")
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "_-.:".contains(c))
    };
    text.match_indices("funcstack").all(|(at, word)| {
        let before = &text[..at];
        let after = text[at + word.len()..].trim_start_matches(['[', '1', ']', '}', '"']);
        let asked = before.ends_with('$') || before.ends_with("${");
        let mut words = after.split_whitespace();
        let compared = matches!(words.next(), Some("=" | "==" | "!="));
        asked && compared && words.next().is_some_and(plain)
    })
}

// `$-` holds the letters of the options that are on, `monitor` among them, which is off while
// the queue runs
fn reads_flags(text: &str) -> bool {
    let named = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices("$-").any(|(at, flags)| {
        let after = text[at + flags.len()..].chars().next();
        !after.is_some_and(named)
    }) || text.contains("${-")
}

// `set WORD...` with no option before the words sets the positional parameters
fn positional(args: &[String]) -> bool {
    args.first().is_some_and(|arg| !arg.starts_with(['-', '+']))
}

fn unknown_names(reason: &Undeferred) -> bool {
    let any = |name: &str| name.split(' ').all(|part| part == ANY);
    matches!(reason, Undeferred::ChangedLater { name, .. } if any(name))
        || matches!(reason, Undeferred::SetAtRuntime { .. })
}

fn names_zero(text: &str) -> Option<Undeferred> {
    let scan = scan::scan(text);
    (!scan.zero_refs.is_empty()).then_some(Undeferred::ZeroReference)
}

fn calls_compinit(lists: &[List]) -> bool {
    let visits = walk::commands(lists);
    visits.iter().any(|(_, visit)| match visit {
        Command::Simple(simple) => {
            walk::command_words(simple)
                .first()
                .and_then(|word| Known::parse(word))
                == Some(Known::Compinit)
        }
        Command::Function(node) if node.is_anonymous() => calls_compinit(&node.body.lists),
        _ => false,
    })
}

#[cfg(test)]
#[path = "../../tests/unit/compile/defer_tests.rs"]
mod tests;
