//! Statements the compiler replaces: sources, helpers it can evaluate now,
//! and the functions oh-my-zsh loads its files through.

mod generic;
mod helpers;
mod omz;

use std::path::{Path, PathBuf};

use crate::syntax::{Simple, Word};

use super::{Compiler, Cx, Mode, Origin};
use crate::diag::{Declined, Unknowable};
use crate::emit::compdump;
use crate::eval::expand::{self, Env, Var};
use crate::eval::options::Opt;
use crate::eval::state::State;
use crate::exec::observe;
use crate::integrations::compinit::{self, Dumped};
use crate::syntax::known::Known;
use crate::syntax::quote;
use crate::syntax::script::Script;
use crate::syntax::walk;

const RECURSION: usize = 8;

// more files than this under one pattern are not each followed in turn
const MOST_FILES: usize = 256;

pub(super) use generic::{Place, discards_stderr, eval, remove, source, substitute, text};
pub(super) use helpers::{BUNDLED_DEFER, Helper, bundled_queue, cached_eval, helper};
pub(super) use omz::omz_source;

pub(super) fn folds(simple: &Simple) -> bool {
    let words = walk::words(simple);
    match words.as_slice() {
        [defer, source, ..] if Helper::parse(defer) == Some(Helper::Defer) => {
            Known::parse(source) == Some(Known::Source)
        }
        [name, ..] => {
            Known::parse(name) == Some(Known::Source)
                || Helper::parse(name).is_some_and(Helper::folds)
        }
        [] => false,
    }
}

impl Compiler {
    fn inline(&mut self, script: &Script, inner: Cx, rewrite: bool, whole: bool) -> Option<String> {
        // text zsh reads under another emulation stays where it is, to be parsed there
        let emulated = self.progress.state.emulated();
        if emulated && !self.reads_alike(script) {
            let command = if inner.origin.is_some() {
                "source"
            } else {
                "eval"
            };
            self.left_to_runtime(inner.origin, Declined::Emulated);
            self.lose(command, Unknowable::Emulated);
            self.unknown_code();
            return None;
        }
        let analysis = inner.analysis || !rewrite || emulated;
        let mark = self.progress.mark();
        let attempt = self.compile_in(script, &Cx { analysis, ..inner }, whole);
        match attempt {
            Ok(text) if !analysis => {
                self.progress.inlined += 1;
                Some(text)
            }
            Ok(_) => None,
            Err(reason @ (Declined::RcQuotes | Declined::ReadsOn | Declined::ReservedName)) => {
                self.progress.rewind(mark);
                let unknown = match reason {
                    Declined::RcQuotes => Unknowable::RcQuotes,
                    _ => Unknowable::ReadOtherwise,
                };
                self.left_to_runtime(inner.origin, reason);
                self.lose("source", unknown);
                self.unknown_code();
                None
            }
            Err(reason) => {
                self.progress.rewind(mark);
                self.left_to_runtime(inner.origin, reason);
                let _ = self.compile_in(
                    script,
                    &Cx {
                        analysis: true,
                        ..inner
                    },
                    false,
                );
                None
            }
        }
    }

    fn compile_in(&mut self, script: &Script, cx: &Cx, whole: bool) -> Result<String, Declined> {
        if cx.mode == Mode::Function {
            self.enter_function();
        }
        let result = self.compile(script, cx, whole);
        if cx.mode == Mode::Function {
            self.leave_scope();
            self.progress.state.pop_frame();
        }
        result
    }

    fn inline_generated(
        &mut self,
        script: &Script,
        mode: Mode,
        rewrite: bool,
        cx: &Cx,
        whole: bool,
    ) -> Option<String> {
        let location = cx.location();
        let inner = Cx {
            mode,
            origin: None,
            source: location.as_deref().map(Origin::Fixed),
            ..*cx
        };
        let text = self.inline(script, inner, rewrite, whole)?;
        if let Some(location) = location {
            self.define(walk::function_names(&script.program.lists), &location);
        }
        Some(text)
    }

    pub(super) fn inline_file(
        &mut self,
        path: &Path,
        mode: Mode,
        rewrite: bool,
        cx: &Cx,
    ) -> Option<String> {
        self.ended_shell = false;
        let opened = cx.opened(path);
        if opened >= RECURSION {
            self.lose("source", Unknowable::TooDeep);
            self.unknown_code();
            return None;
        }
        let script = match self.read_sourced(path) {
            Ok(script) => script,
            Err(reason) => {
                self.left_to_runtime(Some(path), reason);
                self.lose("source", Unknowable::Unreadable);
                self.unknown_code();
                return None;
            }
        };
        let open = cx.open_file(path);
        let file = Cx {
            mode,
            origin: Some(path),
            source: path.to_str().map(Origin::File),
            ..cx.in_file(&open)
        };
        self.inline(&script, file, rewrite && opened == 0, false)
    }

    fn read_sourced(&self, path: &Path) -> Result<Script, Declined> {
        let text = match (self.inputs.ships(path), self.sticky.regenerated.get(path)) {
            (true, _) => super::HELPERS.to_string(),
            (false, Some(text)) => text.clone(),
            (false, None) => return super::read_script(path),
        };
        Script::parse(text).map_err(Declined::Parse)
    }

    pub(super) fn sourceable(&self, path: &Path) -> bool {
        self.inputs.ships(path) || observe::is_file(path)
    }

    pub(super) fn source_path(&self, word: &Word) -> Option<PathBuf> {
        self.located(word, expand::arg)
    }

    fn located(&self, word: &Word, evaluate: Evaluate) -> Option<PathBuf> {
        let state = &self.progress.state;
        let path = match evaluate(word, state) {
            Some(path) => path,
            None => self
                .inputs
                .resolve(word, state, evaluate)
                .filter(|path| self.inputs.ships(Path::new(path)))?,
        };
        path.starts_with('/').then(|| PathBuf::from(path))
    }

    pub(super) fn shape_of(&self, word: &Word) -> Option<String> {
        only_plain_expansions(word.text())
            .then(|| expand::scalar(word, &Wild(&self.progress.state)))
            .flatten()
            .filter(|shape| shape.contains(WILD))
    }

    /// The words a loop over one pattern may give its parameter, where the
    /// build did not expand the pattern because it does not know in what
    /// order the files come: every file of the directory the pattern may
    /// name, and the pattern itself, which the loop is given where no file
    /// matches. The pattern is plain text, once its parameters are read,
    /// with `*` and `?` in its last part, which no option reads as more
    /// than that; with `case_glob` off it would name files spelled otherwise.
    pub(super) fn pattern_files(&self, words: &[Word]) -> Option<Vec<String>> {
        let [word] = words else {
            return None;
        };
        let state = &self.progress.state;
        let braced = word.parts().is_none_or(|parts| !parts.braces.is_empty());
        let text = expand::scalar(word, state).filter(|_| !braced)?;
        let (dir, name) = text.rsplit_once('/')?;
        let fixed = |part: &str| part.bytes().all(quote::is_plain);
        let wild = name.contains(['*', '?']) && !name.contains("**");
        let cased = state.option(Opt::CaseGlob) == Some(true);
        let plain = text.starts_with('/') && fixed(dir) && name.split(['*', '?']).all(fixed);
        if !(plain && wild && cased) {
            return None;
        }
        let pattern = glob::Pattern::new(name).ok()?;
        let entries = match observe::read_dir_matching(Path::new(dir), name) {
            Ok(entries) => entries.collect(),
            Err(_) if !observe::exists(Path::new(dir)) => Vec::new(),
            Err(_) => return None,
        };
        let mut files = vec![text.clone()];
        for entry in entries {
            let found = entry.ok()?.file_name();
            let found = found.to_str()?;
            if pattern.matches(found) {
                files.push(format!("{dir}/{found}"));
            }
        }
        files.sort();
        files.dedup();
        (files.len() <= MOST_FILES).then_some(files)
    }

    /// Where `compinit` with these arguments keeps its dump. A path the
    /// build does not know is looked for beside `compinit`'s own default,
    /// under any name that starts as that one does.
    pub(super) fn dump_place(&self, args: &[Word]) -> Option<compdump::Place> {
        let state = &self.progress.state;
        let read: Vec<Option<String>> = args.iter().map(|arg| expand::arg(arg, state)).collect();
        let set = |name: &str| match Wild(state).var(name) {
            Var::Scalar(value) if !value.is_empty() => Some(value),
            _ => None,
        };
        let default = || {
            Some(format!(
                "{}/.zcompdump",
                set("ZDOTDIR").or_else(|| set("HOME"))?
            ))
        };
        let named = match compinit::dumped(&read) {
            Some(Dumped::Word(at)) => read[at].clone().or_else(|| self.shape_of(&args[at])),
            Some(Dumped::Default) => default(),
            None => None,
        };
        named
            .and_then(|path| compdump::Place::of(&path, WILD))
            .or_else(|| compdump::Place::of(&format!("{}{WILD}", default()?), WILD))
    }

    pub(super) fn source_any(&mut self, word: &Word, cx: &Cx) {
        let Some(paths) = self.source_candidates(word) else {
            self.unknown_code();
            return;
        };
        let start = self.progress.state.clone();
        let mut joined = start.clone();
        let notes = self.progress.diagnostics.mark();
        for path in paths {
            self.progress.state = start.clone();
            self.inline_file(&path, Mode::Plain, false, cx);
            joined.merge(&self.progress.state);
        }
        self.progress.diagnostics.truncate(notes);
        self.progress.state = joined;
    }

    pub(super) fn source_candidates(&self, word: &Word) -> Option<Vec<PathBuf>> {
        if !only_plain_expansions(word.text()) {
            return None;
        }
        let path = expand::scalar(word, &Wild(&self.progress.state))?;
        let components: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
        let mut dir = PathBuf::from("/");
        for (index, component) in components.iter().enumerate() {
            if !component.contains(WILD) {
                dir.push(component);
                continue;
            }
            let pattern = component
                .split(WILD)
                .map(glob::Pattern::escape)
                .collect::<Vec<_>>()
                .join("*");
            let pattern = glob::Pattern::new(&pattern).ok()?;
            if pattern.matches(".") || pattern.matches("..") {
                return None;
            }
            let Ok(entries) = observe::read_dir_matching(&dir, pattern.as_str()) else {
                return Some(Vec::new());
            };
            let mut found = Vec::new();
            for entry in entries.flatten() {
                let name = entry.file_name();
                if !pattern.matches(&name.to_string_lossy()) {
                    continue;
                }
                let path = entry.path();
                if observe::is_dir(&path) {
                    return None;
                }
                found.push(path);
            }
            let last = index + 1 == components.len();
            return Some(if last { found } else { Vec::new() });
        }
        None
    }

    pub(super) fn shipped_test(&self, operator: &str, word: &Word) -> Option<bool> {
        self.located(word, expand::scalar)
            .filter(|path| self.inputs.ships(path))?;
        match operator {
            "-e" | "-a" | "-f" | "-r" | "-w" => Some(true),
            "-d" | "-x" => Some(false),
            _ => None,
        }
    }

    pub(super) fn static_args(&self, args: &[Word]) -> Option<Vec<String>> {
        args.iter()
            .map(|arg| expand::words(arg, &self.progress.state))
            .collect::<Option<Vec<_>>>()
            .map(|values| values.concat())
    }
}

type Evaluate = fn(&Word, &dyn Env) -> Option<String>;

const WILD: char = '\u{1}';

struct Wild<'a>(&'a State);

impl Env for Wild<'_> {
    fn var(&self, name: &str) -> Var {
        match self.0.var(name) {
            Var::Unknown => Var::Scalar(
                self.0
                    .shape(name)
                    .map_or_else(|| WILD.to_string(), str::to_string),
            ),
            known => known,
        }
    }

    fn option(&self, option: Opt) -> Option<bool> {
        self.0.option(option)
    }
}

fn only_plain_expansions(word: &str) -> bool {
    fn named(rest: &str) -> (usize, &str) {
        let after = rest.trim_start_matches(|c: char| c == '_' || c.is_ascii_alphanumeric());
        (rest.len() - after.len(), after)
    }
    word.match_indices('$').all(|(at, _)| {
        let rest = &word[at + 1..];
        match rest.strip_prefix('{') {
            Some(inner) => {
                let (length, after) = named(inner);
                length > 0
                    && (after.starts_with('}') || after.starts_with(":-") || after.starts_with('-'))
            }
            None => {
                let (length, after) = named(rest);
                length > 0 && !after.starts_with([':', '['])
            }
        }
    })
}

fn unfollowed(compiler: &mut Compiler) -> (Option<String>, bool) {
    compiler.unknown_code();
    (None, false)
}

fn function_call(body: &str, args: &[String]) -> String {
    let args: Vec<String> = args.iter().map(|arg| quote::word(arg)).collect();
    let newline = if body.ends_with('\n') { "" } else { "\n" };
    format!("() {{\n{body}{newline}}} {}\n", args.join(" "))
}
