//! Statements the compiler replaces: sources, helpers it can evaluate now,
//! and the functions oh-my-zsh loads its files through.

mod generic;
mod helpers;
mod omz;

use std::path::{Path, PathBuf};

use crate::syntax::Simple;

use super::{Compiler, Cx, Mode, Origin};
use crate::diag::Declined;
use crate::eval::expand::{self, Mode as Expand};
use crate::syntax::known::Known;
use crate::syntax::quote;
use crate::syntax::script::Script;
use crate::syntax::walk;

pub(super) use generic::{Place, discards_stderr, eval, remove, source, substitute};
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
        let analysis = inner.analysis || !rewrite;
        let mark = self.progress.mark();
        let attempt = self.compile_in(script, &Cx { analysis, ..inner }, whole);
        match attempt {
            Ok(text) if !analysis => {
                self.progress.inlined += 1;
                Some(text)
            }
            Ok(_) => None,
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
            self.progress.state.push_frame();
        }
        let result = self.compile(script, cx, whole);
        if cx.mode == Mode::Function {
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
        if cx.is_open(path) {
            if let Ok(script) = self.read_sourced(path) {
                self.forget(&script.program.lists);
            }
            return None;
        }
        let script = match self.read_sourced(path) {
            Ok(script) => script,
            Err(reason) => {
                self.left_to_runtime(Some(path), reason);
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
        self.inline(&script, file, rewrite, false)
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
        self.inputs.ships(path) || path.is_file()
    }

    pub(super) fn source_path(&self, word: &str) -> Option<PathBuf> {
        let state = &self.progress.state;
        let path = match expand::scalar(word, state) {
            Some(path) => path,
            None => self
                .inputs
                .resolve(word, state)
                .filter(|path| self.inputs.ships(Path::new(path)))?,
        };
        path.starts_with('/').then(|| PathBuf::from(path))
    }

    pub(super) fn shipped_test(&self, operator: &str, word: &str) -> Option<bool> {
        self.source_path(word)
            .filter(|path| self.inputs.ships(path))?;
        match operator {
            "-e" | "-a" | "-f" | "-r" | "-w" => Some(true),
            "-d" | "-x" => Some(false),
            _ => None,
        }
    }

    fn static_args(&self, args: &[String]) -> Option<Vec<String>> {
        args.iter()
            .map(|arg| expand::words(arg, &self.progress.state, Expand::Args))
            .collect::<Option<Vec<_>>>()
            .map(|values| values.concat())
    }
}

fn function_call(body: &str, args: &[String]) -> String {
    let args: Vec<String> = args.iter().map(|arg| quote::word(arg)).collect();
    let newline = if body.ends_with('\n') { "" } else { "\n" };
    format!("() {{\n{body}{newline}}} {}\n", args.join(" "))
}
