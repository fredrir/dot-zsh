//! What code the compiler does not follow may change, applied to the build state.

use std::collections::BTreeSet;

use crate::syntax::{Command, List, Operation, Part, Word};

use super::Compiler;
use super::changes::runs_code;
use super::ledger::{Key, Namespace, Touch, wild};
use crate::diag::{Diagnostic, Unknowable};
use crate::eval::expand::{Env, Var};
use crate::eval::shared::Shared;
use crate::syntax::edits::Edits;
use crate::syntax::known::Known;
use crate::syntax::walk;

pub(super) const SETTLE: usize = 8;

pub(super) struct BeforeStatement {
    reported: usize,
    command: String,
    reason: Unknowable,
    any_function: bool,
}

impl Compiler {
    pub(super) fn watch(&self, list: &List) -> Option<BeforeStatement> {
        let state = &self.progress.state;
        if self.dead || !state.knows() {
            return None;
        }
        let command = &list.sublist.pipe.command;
        let Command::Simple(simple) = command else {
            return Some(BeforeStatement {
                reported: self.progress.diagnostics.unknown_after(),
                command: kind(command).to_string(),
                reason: Unknowable::AnyName,
                any_function: state.any_function(),
            });
        };
        let invoked = walk::invoked(&simple.words);
        let name = invoked.first().map_or("", Word::text);
        let words = simple
            .words
            .iter()
            .chain(simple.assigns.iter().map(|assign| &assign.name));
        let unknown: Vec<String> = words
            .clone()
            .flat_map(|word| unknown_parameters(word, state))
            .collect();
        let unfollowed = |function| !state.follows(function);
        let reason = match () {
            () if state.functions.get(name).is_some_and(unfollowed) => Unknowable::FunctionEmulated,
            () if !state.functions.contains_key(name) && state.opaque(name, false) => {
                match state
                    .any_function_since()
                    .filter(|_| !state.opaque(name, true))
                {
                    Some(statement) => Unknowable::MayBeFunction(statement.to_string()),
                    None => Unknowable::FunctionNotRead,
                }
            }
            () if walk::named(name) == Some(Known::Trap) => Unknowable::Fires,
            () if words.clone().any(|word| runs_code(word.text())) => Unknowable::RunsCode,
            () if unknown.is_empty() => Unknowable::AnyName,
            () => {
                let roots: BTreeSet<String> = unknown
                    .iter()
                    .flat_map(|name| state.root_causes(name))
                    .collect();
                let named: Vec<String> = match roots.is_empty() {
                    true => unknown
                        .into_iter()
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect(),
                    false => roots.into_iter().collect(),
                };
                Unknowable::Parameter(named.join(", "))
            }
        };
        Some(BeforeStatement {
            reported: self.progress.diagnostics.unknown_after(),
            command: name.to_string(),
            reason,
            any_function: state.any_function(),
        })
    }

    pub(super) fn noticed(&mut self, watch: Option<BeforeStatement>) {
        let Some(watch) = watch else {
            return;
        };
        if !watch.any_function && self.progress.state.any_function() {
            let place = self.place.as_deref().unwrap_or("generated code");
            let statement = format!("{} at {place}", watch.command);
            self.progress.state.any_function_from(statement);
        }
        if !self.progress.state.knows()
            && self.progress.diagnostics.unknown_after() == watch.reported
        {
            self.report_unknown(&watch.command, watch.reason);
        }
    }

    pub(super) fn lose(&mut self, command: &str, reason: Unknowable) {
        if !self.dead && self.progress.state.knows() {
            self.report_unknown(command, reason);
        }
    }

    fn report_unknown(&mut self, command: &str, reason: Unknowable) {
        let place = self
            .place
            .clone()
            .unwrap_or_else(|| "generated code".to_string());
        self.progress.diagnostics.warn(Diagnostic::UnknownAfter {
            place,
            command: command.to_string(),
            reason,
        });
    }

    pub(super) fn forget(&mut self, lists: &[List]) {
        let touches = self.record_unfollowed(lists);
        self.alias_unfollowed(lists);
        self.apply(&touches);
        self.sticky.emulation_changed |=
            walk::changes_emulation_in(lists, self.progress.state.in_function());
    }

    pub(super) fn forget_node(&mut self, command: &Command) {
        let touches = self.record_node(command);
        self.apply(&touches);
    }

    pub(super) fn unknown_code(&mut self) {
        self.declare_unknown(true);
        let touches = self.record_unknown();
        self.apply(&touches);
    }

    pub(super) fn apply(&mut self, touches: &[(Touch, Key)]) {
        for (touch, (kind, name)) in touches {
            if *touch == Touch::Call {
                continue;
            }
            let any = wild(name);
            let state = &mut self.progress.state;
            match kind {
                Namespace::Var if any => {
                    state.forget_vars();
                    state.options.forget_all();
                }
                Namespace::Var if name.starts_with('$') => {}
                Namespace::Var if name == "options" => state.options.forget_all(),
                Namespace::Var => state.forget(name),
                Namespace::Function if any => {
                    state.forget_functions();
                    self.progress.ledger.forget_bodies();
                }
                Namespace::Function if !self.progress.ledger.has_body(name) => {
                    state.define_opaque(name);
                }
                Namespace::Option => state.options.forget(name),
                Namespace::Zstyle => {
                    let style = name.rsplit_once(' ').map(|(_, style)| style);
                    state.define_style(style.filter(|_| !any));
                    state.omz_alias_styles |=
                        any || (name.starts_with(":omz:") && name.ends_with(" aliases"));
                }
                _ => {}
            }
        }
    }

    /// What code that ran elsewhere and set these names leaves of the
    /// state: each of them unknown.
    pub(super) fn set_elsewhere(&mut self, set: &[(Touch, Key)]) {
        self.alias_touches(set, false);
        self.apply(set);
        let state = &mut self.progress.state;
        for (_, (kind, name)) in set {
            match kind {
                Namespace::Alias if state.aliases.contains(name) => {
                    state.aliases.remove(name);
                }
                Namespace::Function if !wild(name) => state.may_be_function(name),
                _ => {}
            }
        }
        if set.iter().any(|(_, (_, name))| wild(name)) {
            state.aliases = Shared::default();
        }
        state.set_positional(None);
    }

    pub(super) fn settle_loop(&mut self, pass: impl Fn(&mut Self, &mut Edits)) {
        for _ in 0..SETTLE {
            let head = self.progress.state.clone();
            let reported = self.progress.diagnostics.unknown_after();
            let mark = self.progress.mark();
            pass(self, &mut Edits::default());
            let mut next = head.clone();
            next.merge(&self.progress.state);
            let lost = self.progress.diagnostics.unknown_after_since(reported);
            self.progress.rewind(mark);
            for diagnostic in lost {
                self.progress.diagnostics.warn(diagnostic);
            }
            if next == head {
                return;
            }
            self.progress.state = next;
        }
        self.lose("loop", Unknowable::Unsettled);
        self.unknown_code();
    }
}

fn kind(command: &Command) -> &'static str {
    match command {
        Command::Simple(_) => "command",
        Command::Subshell(_) => "( )",
        Command::Group(_) => "{ }",
        Command::For(_) => "for",
        Command::Case(_) => "case",
        Command::If(_) => "if",
        Command::While(_) => "while",
        Command::Repeat(_) => "repeat",
        Command::Function(_) => "function",
        Command::Time(_) => "time",
        Command::Cond(_) => "[[ ]]",
        Command::Arith(_) => "(( ))",
        Command::Try(_) => "always",
        Command::Redirected(inner, _) => kind(inner),
    }
}

pub(super) fn unknown_parameters(word: &Word, env: &dyn Env) -> Vec<String> {
    fn find(parts: &[Part], env: &dyn Env, out: &mut Vec<String>) {
        for part in parts {
            match part {
                Part::Double(inner) => find(inner, env, out),
                Part::Param(param) => {
                    if env.var(&param.name) == Var::Unknown {
                        out.push(param.name.clone());
                    }
                    match &param.operation {
                        Operation::Default { word, .. }
                        | Operation::Alternate { word, .. }
                        | Operation::Filter(word) => find(word, env, out),
                        Operation::Index(index) => find(&index.word, env, out),
                        Operation::None | Operation::Modifiers(_) => {}
                    }
                }
                Part::Text { .. } | Part::Quoted(_) | Part::Unknown => {}
            }
        }
    }
    let mut out = Vec::new();
    if let Some(parts) = word.parts() {
        find(&parts.list, env, &mut out);
    }
    out
}
