//! Walks startup code in execution order, tracking build-time state, and
//! rewrites what that state decides: sources, helpers and folded commands.

mod aliases;
mod ambient;
mod arguments;
mod barrier;
mod bindkey;
mod branches;
mod changes;
pub(crate) mod completions;
pub(crate) mod constants;
pub(crate) mod defer;
mod effects;
mod emulation;
mod exits;
mod functions;
mod hooks;
mod inputs;
mod ledger;
mod listings;
mod lookups;
mod loops;
mod modules;
mod refusals;
pub(crate) mod regenerate;
mod returns;
mod rollback;
mod rules;
mod scope;
mod search;
mod simple;
mod snapshots;
mod statements;
pub(crate) mod system;
mod text;
mod traps;
mod truth;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::diag::{Declined, Diagnostic, Diagnostics, Error, Result};
use crate::eval::alias;
use crate::eval::expand;
use crate::eval::options::Opt;
use crate::eval::state::State;
use crate::exec::cache::Cache;
use crate::exec::fold::Folder;
use crate::syntax::edits::Edits;
use crate::syntax::scan::{self, ZeroForm};
use crate::syntax::script::{self, Script};
use crate::syntax::walk;
use crate::syntax::{List, lexer, quote};
use completions::Completions;
use constants::Constants;
use defer::Deferral;
use inputs::Inputs;
use rollback::{Progress, Sticky};
use scope::{Cx, Mode, Origin};
use system::AliasChange;

pub(crate) use inputs::Ownership;
pub(crate) use listings::unlisted;
pub(crate) use text::eval_statement;

pub(crate) const RESUME: &str = "TRY_BLOCK_ERROR=0";

const STOPPED: &str = "typeset -g _dot_zsh_stopped=$TRY_BLOCK_ERROR";

const STATUS: &str = include_str!("../../assets/status.zsh");

const RAISE: &str = include_str!("../../assets/raise.zsh");

const RETURNED: &str = include_str!("../../assets/returned.zsh");

pub(crate) const HELPERS: &str = include_str!("../../assets/helpers.zsh");

fn block(code: &str, always: &str) -> String {
    let newline = if code.ends_with('\n') { "" } else { "\n" };
    format!("{{\n{code}{newline}}} always {{ {always} }}")
}

pub(crate) struct Settings {
    pub ownership: Ownership,
    pub state: State,
    pub folder: Folder,
    pub path_helper_root: String,
    pub zsh: Option<PathBuf>,
    pub deferral: Deferral,
    pub completions: Completions,
    pub build_path: Vec<PathBuf>,
    pub helpers: Option<PathBuf>,
    pub fallback: BTreeMap<String, Option<String>>,
}

pub(crate) struct Output {
    pub body: String,
    pub state: State,
    pub cache: Cache,
    pub constants: Constants,
    pub helpers: Vec<&'static str>,
    pub origins: BTreeMap<String, String>,
    pub generated: Vec<regenerate::Generated>,
    pub completions: Completions,
    pub dumps: Vec<crate::emit::compdump::Place>,
    pub diagnostics: Diagnostics,
    pub inlined: usize,
    pub folded: usize,
    pub deferred: usize,
    alias_seen: alias::Seen,
}

impl Output {
    pub(crate) fn mentions_alias_set_before(&self, text: &str) -> bool {
        lexer::words(text).is_none_or(|words| {
            alias::mentioned(text, &words, &alias::Table::default(), &self.alias_seen)
        })
    }
}

pub(crate) struct Compiler {
    inputs: Inputs,
    folder: Folder,
    progress: Progress,
    sticky: Sticky,
    ended_shell: bool,
    place: Option<String>,
    dead: bool,
    loops: Vec<loops::Frame>,
    drains: Vec<Option<usize>>,
    scopes: Vec<barrier::Scoped>,
    parts: Option<defer::Parts>,
    lookups: Vec<(Range<usize>, String)>,
    returns: returns::Hidden,
    stops: bool,
    emulating: usize,
    misread: Option<Declined>,
}

impl Compiler {
    pub(crate) fn new(settings: Settings) -> Self {
        Self {
            inputs: Inputs::new(
                settings.ownership,
                settings.zsh,
                settings.path_helper_root,
                settings.build_path,
                settings.deferral,
                settings.helpers,
                settings.fallback,
            ),
            folder: settings.folder,
            progress: Progress::new(settings.state, settings.completions),
            sticky: Sticky::default(),
            ended_shell: false,
            place: None,
            dead: false,
            loops: Vec::new(),
            drains: Vec::new(),
            scopes: Vec::new(),
            parts: None,
            lookups: Vec::new(),
            returns: returns::Hidden::default(),
            stops: false,
            emulating: 0,
            misread: None,
        }
    }

    pub(crate) fn analyze(&mut self, path: &Path) -> Result<()> {
        let script = read(path)?;
        let parse = alias::Table::default();
        let cx = Cx {
            mode: Mode::Root,
            origin: Some(path),
            analysis: true,
            ..Cx::top(&parse)
        };
        let file = cx.open_file(path);
        self.compile(&script, &cx.in_file(&file), false)
            .map(drop)
            .map_err(|reason| Error::Script {
                path: path.to_path_buf(),
                reason,
            })
    }

    pub(crate) fn root(&mut self, path: &Path) -> Result<String> {
        let script = read(path)?;
        self.sticky
            .alias_seen
            .extend(alias::Seen::from_table(&self.progress.state.alias_table));
        let parse = alias::Table::default();
        let cx = Cx {
            mode: Mode::Root,
            source: path.to_str().map(Origin::File),
            ..Cx::top(&parse)
        };
        let file = cx.open_file(path);
        self.compile(&script, &cx.in_file(&file), false)
            .map(|text| self.compile_queued(text, &cx))
            .map_err(|reason| Error::Script {
                path: path.to_path_buf(),
                reason,
            })
    }

    /// Runs `pass` over the target, global startup files included, until a pass
    /// leaves no unit to compile in place and no completion file to read anew.
    /// `pass` gives the text of the whole target beside what it made.
    ///
    /// A pass is run again only for a place it was the first to record: a unit
    /// to keep in place, a compinit section to cut short, a completion file.
    /// A place is recorded once and a recorded place is never a unit again, so
    /// there is at most one more pass than there are places. A pass that asks
    /// for another and recorded none is an error and not another pass.
    pub(crate) fn passes<T>(
        &mut self,
        mut pass: impl FnMut(&mut Self) -> Result<(T, String)>,
    ) -> Result<(T, String)> {
        loop {
            let mark = self.progress.mark();
            let recorded = self.sticky.recorded();
            let emulation_changed = self.sticky.emulation_changed;
            let done = pass(self);
            let again = match &done {
                Ok((_, text)) => self.overlay_regenerated() | self.units_refused(text),
                Err(_) => false,
            };
            if !again {
                self.note_refused();
                return done;
            }
            if self.sticky.recorded() <= recorded {
                return Err(Error::Unsettled);
            }
            self.progress.rewind(mark);
            self.sticky.emulation_changed = emulation_changed;
        }
    }

    pub(crate) fn apply_aliases(&mut self, change: &AliasChange) {
        change.apply(&mut self.progress.state);
    }

    pub(crate) fn report(&mut self, diagnostic: Diagnostic, own: bool) {
        self.progress.diagnostics.push(diagnostic, own);
    }

    pub(crate) fn finish(mut self, body: String) -> Result<Output> {
        if !self.progress.redefined.is_empty() {
            return Err(Error::Redefined(self.progress.redefined));
        }
        let (body, deferred) = self.settle_deferral(body);
        let Progress {
            state,
            constants,
            diagnostics,
            origins,
            completions,
            helpers,
            generated,
            inlined,
            folded,
            ..
        } = self.progress;
        Ok(Output {
            body,
            state,
            cache: self.folder.cache,
            constants,
            helpers,
            origins,
            generated,
            completions,
            dumps: self.sticky.dumps.into_iter().collect(),
            diagnostics,
            inlined,
            folded,
            deferred,
            alias_seen: self.sticky.alias_seen,
        })
    }

    fn left_to_runtime(&mut self, origin: Option<&Path>, reason: Declined) {
        let own = origin.is_none_or(|path| self.inputs.owns(path));
        let origin = origin.map(Path::to_path_buf);
        self.progress
            .diagnostics
            .push(Diagnostic::LeftToRuntime { origin, reason }, own);
    }

    fn define(&mut self, names: impl IntoIterator<Item = String>, location: &str) {
        for name in names {
            self.progress.origins.insert(name, location.to_string());
        }
    }

    fn compile(&mut self, script: &Script, cx: &Cx, whole: bool) -> Result<String, Declined> {
        if let Some(reason) = self.read_otherwise(&script.program.lists, cx, whole) {
            return Err(reason);
        }
        let mut edits = Edits::default();
        let table = whole.then(|| self.progress.state.alias_table.clone());
        let cx = &cx
            .start_script()
            .parsed_with(table.as_ref().unwrap_or(cx.parse));
        let file = matches!(cx.mode, Mode::Plain | Mode::Function)
            .then_some(cx.origin)
            .flatten();
        let zero = file.map(|path| {
            self.progress
                .state
                .set_zero(Some(path.display().to_string()))
        });
        let barriers = self.progress.ledger.barriers.len();
        let outer = self.returns.enter();
        let misread = self.misread.take();
        let (ended, left) = self.sourcing(|this| {
            this.without_loop_control(|this| match whole {
                true => {
                    let ended =
                        this.evaluated(|this| this.compile_lists(script, &mut edits, cx, false));
                    (ended, true)
                }
                false => this.body(|this| this.compile_lists(script, &mut edits, cx, true)),
            })
        });
        self.place_barriers(script, barriers, &mut edits);
        let hidden = self.returns.leave(outer);
        self.ended_shell = ended && !left;
        if let Some(zero) = zero {
            self.progress.state.set_zero(zero);
        }
        let misread = std::mem::replace(&mut self.misread, misread);
        if cx.analysis {
            return Ok(String::new());
        }
        if let Some(reason) = misread.filter(|_| cx.mode != Mode::Root) {
            return Err(reason);
        }
        let returns = returns_rewritten(script, &edits, hidden, cx.mode)?;
        let scan = scan::within(&script.program.lists, 0);
        let stray_prompt = scan.zero_refs.iter().any(|zero| match zero.form {
            ZeroForm::Prompt { file } => {
                !edits.zero_done.contains(&zero.range.start)
                    && (file || !edits.in_function(zero.range.start))
            }
            ZeroForm::Name => false,
        });
        if stray_prompt {
            return Err(Declined::PromptReference);
        }
        let zero = zero_named(script, &scan, cx)?;
        let skeleton = edits.skeleton(script);
        if skeleton != script.text {
            script::parse(&skeleton).map_err(Declined::Rewritten)?;
        }
        let mut text = edits.render(script);
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        if returns > 0 {
            self.use_helper(RETURNED);
            text = format!("repeat 1 do\n{text}done\n_dot_zsh_returned\n");
        }
        let saved = (zero.is_some() && cx.mode != Mode::Function)
            .then(|| format!("__dz0_{}", cx.open_files()));
        let restore = saved.as_ref().map(|saved| format!("0=${saved}"));
        let sourced = matches!(cx.mode, Mode::Plain | Mode::Function) && !whole;
        if cx.mode != Mode::Root && !text.trim().is_empty() {
            let always: Vec<&str> = restore
                .iter()
                .map(String::as_str)
                .chain(sourced.then_some(STOPPED))
                .chain([RESUME])
                .collect();
            text = block(&text, &always.join("; ")) + "\n";
            if sourced {
                self.use_helper(STATUS);
                text.push_str("_dot_zsh_status\n");
            }
        } else if let Some(restore) = &restore {
            text = format!("{text}{restore}\n");
        }
        Ok(match (zero, saved) {
            (Some(origin), Some(saved)) => format!("{saved}=$0 0={origin}\n{text}"),
            (Some(origin), None) => format!("0={origin}\n{text}"),
            (None, _) => text,
        })
    }

    // text zsh reads, or that reads itself, otherwise in the bundle than where it stands
    fn read_otherwise(&self, lists: &[List], cx: &Cx, whole: bool) -> Option<Declined> {
        if cx.mode != Mode::Function && self.reads_rc_quotes(lists) {
            return Some(Declined::RcQuotes);
        }
        if walk::command_word(lists, &expand::reads_on) {
            return Some(Declined::ReadsOn);
        }
        if walk::defines_reserved_word(lists) {
            return Some(Declined::ReservedName);
        }
        let file = cx.mode != Mode::Root && !whole;
        (file && asks_how_run(lists)).then_some(Declined::AsksHowRun)
    }

    fn reads_rc_quotes(&self, lists: &[List]) -> bool {
        let unsure = self.progress.state.options.get(Opt::RcQuotes) != Some(false)
            || walk::any_word(lists, &|word| {
                let word: String = word.chars().filter(|c| *c != '_').collect();
                word.to_ascii_lowercase().contains("rcquotes")
            });
        unsure && walk::any_word(lists, &quote::rc_quoted)
    }

    fn use_helper(&mut self, helper: &'static str) {
        if !self.progress.helpers.contains(&helper) {
            self.progress.helpers.push(helper);
        }
    }
}

// What tells code outside every function how it is being run: read from a
// file, from the text of an `eval`, at which line. Compiled into the bundle it
// would be told otherwise.
const HOW_RUN: &[&str] = &[
    "ZSH_EVAL_CONTEXT",
    "zsh_eval_context",
    "funcstack",
    "functrace",
    "funcfiletrace",
    "funcsourcetrace",
    "LINENO",
];

// The prompt escapes that tell the same: the name and the line of what is
// being run, how deep it is evaluated, and what the parser stands inside.
const HOW_RUN_ESCAPES: &[&str] = &["%N", "%x", "%i", "%I", "%e", "%_", "%^"];

// the spellings of the file's own name that the build writes the name for
const OWN_NAME: [&str; 2] = ["${(%):-%N}", "${(%):-%x}"];

fn asks_how_run(lists: &[List]) -> bool {
    let top = walk::top_level_text(lists);
    let words: Vec<&str> = top.lines().collect();
    let named = words.iter().enumerate().any(|(at, word)| {
        let asks = HOW_RUN.iter().any(|name| word.contains(name));
        asks && !called_to_complete(word, words.get(at + 2).copied())
    });
    named || asks_a_prompt(&words)
}

// Whether code outside every function expands a prompt and one of the
// escapes is written there: in the word that is expanded, or in one a
// parameter may carry to it.
fn asks_a_prompt(words: &[&str]) -> bool {
    let rest = |word: &&str| {
        let own = OWN_NAME.iter();
        own.fold((*word).to_string(), |rest, own| rest.replace(own, ""))
    };
    let flagged = |word: &&str| {
        let rest = rest(word);
        let flags = rest.split("${(").skip(1);
        let mut flags = flags.map(|flags| flags.split(')').next().unwrap_or(flags));
        flags.any(|flags| flags.contains('%'))
    };
    let printed = |at: usize| {
        let options = words[at + 1..].iter();
        let mut options = options.take_while(|word| word.starts_with('-'));
        words[at] == "print" && options.any(|option| option.contains('P'))
    };
    let escaped = |word: &&str| {
        let rest = rest(word);
        HOW_RUN_ESCAPES.iter().any(|escape| rest.contains(escape))
    };
    let expands = words.iter().any(flagged) || (0..words.len()).any(printed);
    expands && words.iter().any(escaped)
}

// What a completion script asks to tell a call of its function from being
// read: whether the function on top is the one it defines. Read from a file
// or compiled into the bundle, none by that name is.
fn called_to_complete(word: &str, against: Option<&str>) -> bool {
    let top = matches!(word.trim_matches('"'), "$funcstack[1]" | "${funcstack[1]}");
    let function = against.map(|name| name.trim_matches(['"', '\'']));
    top && function.is_some_and(|name| name.starts_with('_') && name.bytes().all(quote::is_plain))
}

// What `$0` is where the text of a file names it. Code `emulate` runs may read it where the
// build does not see it: under `sh` and `ksh` a file the code sources keeps the `$0` of the
// file the statement stands in.
fn zero_named(script: &Script, scan: &scan::Scan, cx: &Cx) -> Result<Option<String>, Declined> {
    let emulates =
        cx.mode != Mode::Root && cx.origin.is_some() && walk::emulates_code(&script.program.lists);
    let named = scan
        .zero_refs
        .iter()
        .any(|zero| zero.form == ZeroForm::Name);
    match (emulates || named, cx.mode, cx.origin) {
        (false, _, _) => Ok(None),
        (true, Mode::Startup, _) => Ok(Some("$ZSH_ARGZERO".to_string())),
        (true, Mode::Root, _) | (true, _, None) => Err(Declined::ZeroWithoutSource),
        (true, _, Some(origin)) => Ok(Some(quote::word(&origin.to_string_lossy()))),
    }
}

// How many returns of a file the text layer rewrote; a file compiled into the bundle may hold no other.
fn returns_rewritten(
    script: &Script,
    edits: &Edits,
    hidden: Option<Declined>,
    mode: Mode,
) -> Result<usize, Declined> {
    if !mode.file_scoped() {
        return Ok(0);
    }
    hidden.map_or(Ok(()), Err)?;
    let stated = walk::file_returns(&script.program.lists).ok_or(Declined::SubshellReturn)?;
    match edits.returns_rewritten == stated - edits.returns_omitted {
        true => Ok(edits.returns_rewritten),
        false => Err(Declined::TopLevelReturn),
    }
}

fn read(path: &Path) -> Result<Script> {
    read_script(path).map_err(|reason| Error::Script {
        path: path.to_path_buf(),
        reason,
    })
}

fn read_script(path: &Path) -> Result<Script, Declined> {
    let text = crate::exec::observe::read_to_string(path).map_err(Declined::Read)?;
    Script::parse(text).map_err(Declined::Parse)
}

pub(crate) fn unique_paths(values: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn unique(values: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}
