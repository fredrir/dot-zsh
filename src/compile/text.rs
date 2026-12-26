use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;

use crate::syntax::{Command, Flow, List, Program, Simple, Try};

use super::ledger::{ANY, Namespace};
use super::{Compiler, Cx, Mode, RESUME, block, listings, rules};
use crate::diag::Diagnostic;
use crate::eval::alias;
use crate::eval::expand;
use crate::syntax::edits::Edits;
use crate::syntax::scan::{self, ZeroForm, ZeroRef};
use crate::syntax::script::{self, Script};
use crate::syntax::walk;
use crate::syntax::{self, lexer, quote};

fn contained(code: &str) -> String {
    block(code, RESUME)
}

impl Compiler {
    pub(super) fn text_layer(
        &mut self,
        script: &Script,
        range: Range<usize>,
        line: usize,
        lists: &[List],
        edits: &mut Edits,
        cx: &Cx,
    ) {
        if cx.analysis || self.progress.state.emulated() {
            return;
        }
        let function = match lists {
            [list] => walk::sole(list).and_then(|command| match command {
                Command::Function(node) => Some(node),
                _ => None,
            }),
            _ => None,
        };
        let definition = function.is_some();
        if function.is_some_and(|node| !node.prompted_from_outside()) {
            edits.functions.push(range.clone());
        }
        let layer = Layer {
            range,
            line,
            lists,
            definition,
        };
        if !self.text_edits(script, &layer, edits, cx, true) {
            self.text_edits(script, &layer, edits, cx, false);
        }
    }

    fn text_edits(
        &mut self,
        script: &Script,
        layer: &Layer,
        edits: &mut Edits,
        cx: &Cx,
        inline: bool,
    ) -> bool {
        let text = &script.text[layer.range.clone()];
        let scan = scan::within(layer.lists, layer.range.start);
        let mut candidates = self.candidate_edits(text, &scan, layer, cx, inline);
        if candidates.edits.is_empty() {
            return true;
        }
        candidates.keep_non_overlapping();
        let edited = candidates.apply_to(text);
        let Some(expected) = candidates.expected(layer.lists) else {
            return false;
        };
        if !same_shape(&edited, &expected) {
            return candidates.inlined.is_empty();
        }
        self.accept_edits(text, &scan, layer, candidates, edits, cx);
        true
    }

    fn candidate_edits(
        &mut self,
        text: &str,
        scan: &scan::Scan,
        layer: &Layer,
        cx: &Cx,
        inline: bool,
    ) -> Candidates {
        let functions = layer.definition || walk::contains_function(layer.lists);
        let place = rules::Place {
            current: !functions && cx.scope.loops == 0,
            top_level: !functions
                && cx.mode != Mode::Function
                && !self.progress.state.in_function()
                && self.progress.ledger.collecting().is_none(),
        };
        let body = match layer.lists.first().and_then(walk::sole) {
            Some(Command::Function(node)) if layer.definition && !node.is_anonymous() => {
                Some(&node.body.lists)
            }
            _ => None,
        };
        let mut candidates = Candidates::default();
        for substitution in &scan.substitutions {
            let inner = &text[substitution.inner.clone()];
            let original = &text[substitution.range.clone()];
            let evaluated = body
                .filter(|_| inline)
                .and_then(|body| self.inline_eval(text, substitution, body));
            if let Some((statement, value, program)) = evaluated {
                let code = contained(&value);
                candidates.values.insert(statement.start, value);
                candidates
                    .inlined
                    .push((format!("\"{original}\""), program));
                candidates.edits.push((statement, code, Kind::Inline));
            } else if let Some((replacement, value)) = self.fold(inner, substitution) {
                candidates.values.insert(substitution.range.start, value);
                let range = substitution.range.clone();
                candidates.edits.push((range, replacement, Kind::Fold));
            } else if let Some((replacement, helper)) =
                rules::substitute(self, inner, original, place)
            {
                // text standing for a substitution inside `${...}` would be read as a name there
                let replacement = match (substitution.in_param, helper) {
                    (true, None) => quote::held(&replacement),
                    _ => replacement,
                };
                let range = substitution.range.clone();
                candidates
                    .edits
                    .push((range, replacement, Kind::Native(helper)));
            } else if let Some(replacement) =
                listings::listed(layer.lists, layer.range.start, text, substitution)
                    .filter(|_| !self.read_at_runtime(text, cx))
            {
                let range = substitution.range.clone();
                let helper = Kind::Native(Some(listings::HELPER));
                candidates.edits.push((range, replacement, helper));
            }
        }
        for (range, answer) in self.lookups.iter().filter(|_| place.current) {
            let within = layer.range.start <= range.start && range.end <= layer.range.end;
            if within {
                let range = range.start - layer.range.start..range.end - layer.range.start;
                candidates
                    .edits
                    .push((range, answer.clone(), Kind::Native(None)));
            }
        }
        if let Some(origin) = cx.origin {
            for zero in &scan.zero_refs {
                let ZeroForm::Prompt { file } = zero.form else {
                    continue;
                };
                if let Some(replacement) = (file || !functions)
                    .then(|| prompt_replacement(origin, zero))
                    .flatten()
                {
                    candidates
                        .edits
                        .push((zero.range.clone(), replacement, Kind::Zero));
                }
            }
        }
        if cx.mode.file_scoped() && !layer.definition {
            let found = walk::returns(layer.lists).unwrap_or_default();
            let file_level = found.iter().filter(|site| site.depth.is_some()).count();
            let loops = cx.scope.script_loops;
            if file_level > 0
                && let Some(rewrites) = return_edits(layer.range.start, &found, loops)
            {
                candidates.returns = file_level;
                candidates.edits.extend(
                    rewrites
                        .into_iter()
                        .map(|(range, text)| (range, text, Kind::Return)),
                );
            }
        }
        candidates
    }

    fn accept_edits(
        &mut self,
        text: &str,
        scan: &scan::Scan,
        layer: &Layer,
        candidates: Candidates,
        edits: &mut Edits,
        cx: &Cx,
    ) {
        let base = layer.range.start;
        for zero in &scan.zero_refs {
            let folded = candidates.edits.iter().any(|(range, _, kind)| {
                matches!(kind, Kind::Fold | Kind::Inline)
                    && range.start <= zero.range.start
                    && zero.range.end <= range.end
            });
            if folded {
                edits.zero_done.push(base + zero.range.start);
            }
        }
        for (range, replacement, kind) in candidates.edits {
            if matches!(kind, Kind::Fold | Kind::Inline)
                && let Some(value) = candidates.values.get(&range.start)
            {
                let line = layer.line + text[..range.start].matches('\n').count();
                self.define_evaluated(value, &cx.at_line(line));
            }
            match kind {
                Kind::Fold | Kind::Inline => self.progress.folded += 1,
                Kind::Zero => edits.zero_done.push(base + range.start),
                Kind::Native(Some(helper)) if !self.progress.helpers.contains(&helper) => {
                    self.progress.helpers.push(helper);
                }
                Kind::Native(_) | Kind::Return => {}
            }
            edits.replace_bytes(base + range.start..base + range.end, replacement);
        }
        edits.returns_rewritten += candidates.returns;
    }

    fn inline_eval(
        &mut self,
        text: &str,
        substitution: &scan::Substitution,
        body: &[List],
    ) -> Option<(Range<usize>, String, Program)> {
        if !substitution.quoted || substitution.in_param {
            return None;
        }
        let statement = eval_statement(text, substitution)?;
        let output = self.fold_output(&text[substitution.inner.clone()])?;
        let Script {
            text: value,
            program,
            ..
        } = Script::parse(output)
            .ok()
            .filter(|script| !script.program.lists.is_empty())?;
        let top = walk::top_level_text(&program.lists);
        let frames = EVAL_FRAMES.iter().any(|name| top.contains(name));
        let aliased = walk::function_names(&program.lists)
            .iter()
            .any(|name| self.progress.state.aliases.contains(name))
            || lexer::words(&value).is_none_or(|words| {
                alias::mentioned(
                    &value,
                    &words,
                    &self.progress.state.alias_table,
                    &self.sticky.alias_seen,
                )
            });
        if frames || aliased || walk::sets_options(body) || self.parse_options_changed() {
            return None;
        }
        self.sticky.emulation_changed |= walk::changes_emulation_in(&program.lists, true);
        Some((statement, value, program))
    }

    fn parse_options_changed(&self) -> bool {
        self.sticky.emulation_changed
            || self.progress.ledger.events.iter().any(|(_, (kind, name))| {
                *kind == Namespace::Option
                    && (name == ANY || PARSE_OPTIONS.contains(&name.as_str()))
            })
    }

    fn define_evaluated(&mut self, value: &str, cx: &Cx) {
        let Some(location) = cx.location() else {
            return;
        };
        let names = match script::parse(value) {
            Ok(program) => walk::function_names(&program.lists),
            Err(_) => walk::declared_names(value),
        };
        self.define(names, &location);
    }

    fn fold(&mut self, inner: &str, substitution: &scan::Substitution) -> Option<(String, String)> {
        let value = self.fold_output(inner)?;
        if !substitution.quoted && !substitution.in_param && value.contains([' ', '\t', '\n', '\0'])
        {
            return None;
        }
        Some((
            format!("${{{}}}", self.progress.constants.name(value.clone())),
            value,
        ))
    }

    pub(super) fn fold_output(&mut self, inner: &str) -> Option<String> {
        let program = script::parse(inner).ok()?;
        let [list] = program.lists.as_slice() else {
            return None;
        };
        let simple = walk::sole_simple(list)?;
        if !simple.assigns.is_empty() || !simple.redirects.iter().all(rules::discards_stderr) {
            return None;
        }
        let argv: Vec<String> = simple
            .words
            .iter()
            .map(|word| expand::words(word, &self.progress.state))
            .collect::<Option<Vec<_>>>()?
            .concat();
        let known = self.progress.state.exports_known() && !self.not_the_program(&argv[0]);
        if !self.folder.applies(&argv, &self.progress.state) || !known {
            return None;
        }
        match self.folder.run(&argv, &self.progress.state) {
            Ok(Ok(output)) => Some(output.trim_end_matches('\n').to_string()),
            Ok(Err(failure)) => {
                self.progress
                    .diagnostics
                    .warn(Diagnostic::FoldFailed(failure));
                None
            }
            Err(error) => {
                self.progress
                    .diagnostics
                    .warn(Diagnostic::FoldFailed(error.to_string()));
                None
            }
        }
    }
}

pub(super) const EVAL_FRAMES: &[&str] = &[
    "funcstack",
    "functrace",
    "funcfiletrace",
    "funcsourcetrace",
    "zsh_eval_context",
    "ZSH_EVAL_CONTEXT",
    "LINENO",
    "%N",
    "%i",
    "%I",
];

const PARSE_OPTIONS: &[&str] = &[
    "aliases",
    "cshjunkieloops",
    "cshjunkiequotes",
    "ignorebraces",
    "ignoreclosebraces",
    "kshglob",
    "multibyte",
    "multifuncdef",
    "posixaliases",
    "posixidentifiers",
    "rcquotes",
    "shglob",
    "shortloops",
    "shortrepeat",
];

struct Layer<'a> {
    range: Range<usize>,
    line: usize,
    lists: &'a [List],
    definition: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Fold,
    Inline,
    Zero,
    Return,
    Native(Option<&'static str>),
}

#[derive(Default)]
struct Candidates {
    edits: Vec<(Range<usize>, String, Kind)>,
    values: BTreeMap<usize, String>,
    inlined: Vec<(String, Program)>,
    returns: usize,
}

impl Candidates {
    fn keep_non_overlapping(&mut self) {
        self.edits
            .sort_by_key(|(range, _, _)| (range.start, std::cmp::Reverse(range.end)));
        let mut accepted = Vec::new();
        let mut end = 0;
        for edit in std::mem::take(&mut self.edits) {
            if edit.0.start >= end {
                end = edit.0.end;
                accepted.push(edit);
            } else if edit.2 == Kind::Return {
                self.returns = 0;
            }
        }
        self.edits = accepted;
    }

    fn apply_to(&self, text: &str) -> String {
        let mut edited = String::with_capacity(text.len());
        let mut position = 0;
        for (range, replacement, _) in &self.edits {
            edited.push_str(&text[position..range.start]);
            edited.push_str(replacement);
            position = range.end;
        }
        edited.push_str(&text[position..]);
        edited
    }

    fn expected<'a>(&self, lists: &'a [List]) -> Option<Cow<'a, [List]>> {
        let lists: Cow<'a, [List]> = match self.returns {
            0 => Cow::Borrowed(lists),
            _ => {
                let left = script::parse("{ _dot_zsh_return=0; break; }").ok()?;
                let group = walk::sole(left.lists.first()?)?.clone();
                let returned = |simple: &Simple| {
                    let control = simple.control.as_ref()?;
                    (control.flow == Flow::Return).then(|| group.clone())
                };
                Cow::Owned(syntax::replace_outside_functions(lists, &returned))
            }
        };
        if self.inlined.is_empty() {
            return Some(lists);
        }
        let resume = script::parse(RESUME).ok()?;
        let evaluated = |simple: &Simple| {
            let words = walk::words(simple);
            let [eval, arg] = words.as_slice() else {
                return None;
            };
            let plain = simple.assigns.is_empty() && simple.redirects.is_empty();
            self.inlined
                .iter()
                .find(|(quoted, _)| plain && eval == "eval" && quoted == arg)
                .map(|(_, program)| {
                    Command::Try(Try {
                        body: program.clone(),
                        always: resume.clone(),
                    })
                })
        };
        Some(Cow::Owned(syntax::replace_in_functions(&lists, &evaluated)))
    }
}

fn same_shape(edited: &str, expected: &[List]) -> bool {
    script::parse(edited).is_ok_and(|program| syntax::same_shape(&program.lists, expected))
}

pub(crate) fn eval_statement(
    text: &str,
    substitution: &scan::Substitution,
) -> Option<Range<usize>> {
    let before = text[..substitution.range.start].strip_suffix('"')?;
    let head = before.trim_end_matches([' ', '\t']);
    let start = head.strip_suffix("eval")?.len();
    let bounded = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || matches!(c, ';' | '{' | '(' | '&' | '|'));
    let end = substitution.range.end;
    (bounded && head.len() < before.len() && text[end..].starts_with('"')).then_some(start..end + 1)
}

fn prompt_replacement(origin: &Path, zero: &ZeroRef) -> Option<String> {
    let origin = origin
        .to_str()
        .filter(|origin| quote::is_plain_path(origin))?;
    Some(match zero.in_param {
        true => quote::held(origin),
        false => origin.to_string(),
    })
}

fn return_edits(
    base: usize,
    returns: &[walk::Return],
    loops: usize,
) -> Option<Vec<(Range<usize>, String)>> {
    returns
        .iter()
        .filter_map(|found| Some((found, found.depth? + loops)))
        .map(|(found, depth)| {
            let plain = found.argument.as_deref().is_none_or(|argument| {
                argument.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || matches!(byte, b'_' | b'-' | b'$' | b'{' | b'}' | b'?' | b'#')
                })
            });
            let status = found
                .argument
                .as_deref()
                .map_or_else(|| "$?".to_string(), |argument| format!("$(( {argument} ))"));
            let leave = match depth {
                0 => "break".to_string(),
                depth => format!("break {}", depth + 1),
            };
            let replacement = format!("{{ _dot_zsh_return={status}; {leave}; }}");
            let range = found.range.start - base..found.range.end - base;
            plain.then_some((range, replacement))
        })
        .collect()
}
