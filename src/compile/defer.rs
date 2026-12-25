//! Code run after the first prompt through the shipped helper `defer`: oh-my-zsh
//! plugins, `cached_eval` output, sourced files and oh-my-zsh's compinit
//! section, each wrapped in a function and queued at its original place.

use std::collections::BTreeSet;
use std::ops::{Range, RangeInclusive};
use std::path::{Path, PathBuf};

use crate::syntax::{Command, List, Word};
use glob::Pattern;

use super::barrier::Cover;
use super::ledger::{self, ANY, COMPS, Names, Namespace, Touch, Unit};
use super::rollback::Kept;
use super::rules::{BUNDLED_DEFER, Helper, bundled_queue};
use super::{Compiler, Cx, Mode};
use crate::config;
use crate::diag::{Diagnostic, Error, Result, Undeferred};
use crate::integrations::autosuggest;
use crate::syntax::edits::Edits;
use crate::syntax::known::Known;
use crate::syntax::scan;
use crate::syntax::script::{self, Script};
use crate::syntax::walk::{self, local_option};

const PROMPT: &str = "[[ -o zle && ! -v ZSH_EXECUTION_STRING && ! -v ZSH_SCRIPT ]]";

const QUEUE: &str = "typeset -ga __dz_fpath=(\"${fpath[@]}\")\n\
compdef() { @DEFER@ \": __dz_defer; compdef ${(j: :)${(@q)@}}\" }\n";

const FPATH: &str = "local -a fpath=(\"${__dz_fpath[@]}\")\nunset __dz_fpath\n";

const UNQUEUE: &str =
    "[[ $functions[compdef] == *'defer \": __dz_defer; compdef '* ]] && unfunction compdef\n";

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Window {
    pub lists: Range<usize>,
    pub lines: RangeInclusive<usize>,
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
                let reason =
                    hazard(&program.lists).or_else(|| scope_hazard(&names, &program.lists));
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

    // what was compiled as a unit differs from the same code compiled in place, so the target is compiled again
    fn refuse(&mut self, place: &Path, window: bool, reason: Undeferred, settled: bool) {
        let kept = Kept { reason, settled };
        self.sticky
            .in_place
            .entry((place.to_path_buf(), window))
            .or_insert(kept);
        self.sticky.recompile = true;
    }

    // a queued unit leaves the status of queueing it, not of its last command
    pub(super) fn status_read(&mut self, before: usize, next: Option<&List>) -> usize {
        let units = self.progress.ledger.units.len();
        if units == before || !next.is_some_and(walk::reads_status) {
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
        let cover = self.cover(text);
        let kept = self.kept(&units, &cover);
        for (index, unit) in units.iter().enumerate().filter(|(index, _)| kept[*index]) {
            let mut others = kept.clone();
            others[index] = false;
            let conflicts = self.conflicts(&units, &others, unit, &cover);
            let named = conflicts.iter().position(|reason| !unknown_names(reason));
            if let Some(reason) = conflicts.get(named.unwrap_or(0)) {
                self.refuse(&unit.place, unit.window, reason.clone(), true);
            }
        }
        self.progress.ledger.units = units;
        std::mem::take(&mut self.sticky.recompile)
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

    fn kept(&self, units: &[Unit], cover: &Cover) -> Vec<bool> {
        let mut kept = vec![false; units.len()];
        let mut changed = true;
        while changed {
            changed = false;
            for (index, unit) in units.iter().enumerate() {
                if !kept[index] && !self.conflicts(units, &kept, unit, cover).is_empty() {
                    kept[index] = true;
                    changed = true;
                }
            }
        }
        kept
    }

    // the barriers that run a queued unit ahead of something it has to come before
    fn relied(&self, units: &[Unit], kept: &[bool], cover: &Cover) -> BTreeSet<usize> {
        let deferred = units.iter().zip(kept).filter(|(_, kept)| !**kept);
        deferred
            .flat_map(|(unit, _)| self.clashes(units, kept, unit, cover))
            .filter_map(|(_, drain)| drain)
            .collect()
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
        let name = format!("__dz_defer_{}", self.progress.ledger.units.len() + 1);
        let newline = if body.is_empty() || body.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let defer = self.defer_command();
        let (fpath, unqueue, queue, completions) = if compinit {
            self.progress.ledger.compinit = Some(self.progress.ledger.units.len());
            names.defined.insert((Namespace::Var, COMPS.to_string()));
            names.forget_read("fpath");
            let queue = QUEUE.replace("@DEFER@", defer);
            (FPATH, UNQUEUE, queue, self.progress.completions.place())
        } else {
            ("", "", String::new(), String::new())
        };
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
        });
        (completions + &head, tail)
    }

    // a completion script left to compinit is set where the compinit section runs
    pub(super) fn bound_by_compinit(&mut self, script: &Script) -> bool {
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
        for (at, (touch, key)) in events.iter().enumerate().skip(queued) {
            let touch = match touch {
                Touch::Queued(compinit) if !kept[*compinit] && !drained(*compinit) => continue,
                Touch::Queued(_) => Touch::Define,
                Touch::Asked(compinit) if !kept[*compinit] && !drained(*compinit) => continue,
                Touch::Asked(_) => Touch::Call,
                Touch::Undone | Touch::Code(_) | Touch::Drain(_) | Touch::Rejoin(_) => continue,
                touch => *touch,
            };
            if let Some(reason) = unit.names.conflict(touch, key) {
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
            clashes.extend(
                unit.names
                    .conflict(touch, &key)
                    .map(|reason| (reason, None)),
            );
        }
        clashes
    }

    pub(super) fn settle_deferral(&mut self, mut text: String) -> (String, usize) {
        let units = std::mem::take(&mut self.progress.ledger.units);
        let cover = self.cover(&text);
        let kept = self.kept(&units, &cover);
        let relied = self.relied(&units, &kept, &cover);
        text = self.settle_barriers(text, &relied);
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
        let lists = &script.program.lists;
        let Some(range) = window_lists(lists).filter(|range| calls_compinit(&lists[range.clone()]))
        else {
            self.kept_in_place(origin, Undeferred::NoCompinitSection);
            return None;
        };
        if walk::file_returns(&lists[range.clone()]) != Some(0) {
            self.kept_in_place(origin, Undeferred::CompinitReturn);
            return None;
        }
        let Some(lines) = owned_lines(script, &range) else {
            self.kept_in_place(origin, Undeferred::CompinitSharesLines);
            return None;
        };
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
    ) {
        let bytes = script.byte_range(&window.lines);
        let text = edits.render_within(script, bytes.clone());
        let reason = match script::parse(&text) {
            Ok(program) => hazard(&program.lists)
                .or_else(|| names_zero(&text))
                .or_else(|| scope_hazard(&names, &program.lists)),
            Err(_) => Some(Undeferred::SectionUnparsed),
        };
        if let Some(reason) = reason.or_else(|| self.progress.ledger.spoiled.take()) {
            self.refuse(origin, true, reason, false);
            self.record_in_place(&names);
            return;
        }
        let (head, tail) = self.wrapper(&text, true, true, origin, names);
        edits.replace_bytes(bytes.start..bytes.start, head);
        edits.replace_bytes(bytes.end..bytes.end, tail);
    }
}

fn scope_hazard(names: &Names, lists: &[List]) -> Option<Undeferred> {
    if names.defines_var("precmd_functions") {
        return Some(Undeferred::PrecmdHook);
    }
    (names.defines_var("fpath") && calls_compinit(lists)).then_some(Undeferred::FpathWithCompinit)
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
            Some(Known::Setopt | Known::Unsetopt) if args.iter().any(|arg| local_option(arg)) => {
                Some(Undeferred::LocalOptions)
            }
            Some(Known::Return) => Some(Undeferred::Return),
            _ if walk::ends_shell(simple) => Some(Undeferred::EndsShell),
            Some(Known::Break | Known::Continue) if depth == 0 => Some(Undeferred::LoopControl),
            _ => None,
        }
    })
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
