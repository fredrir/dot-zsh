use crate::syntax::{Assign, Simple, Value};

use super::rules::{self, Helper};
use super::{Compiler, Cx, Mode};
use crate::diag::Declined;
use crate::eval::expand::{self, Env, Mode as Expand, Var};
use crate::syntax::known::Known;
use crate::syntax::walk;

impl Compiler {
    pub(super) fn simple(
        &mut self,
        simple: &Simple,
        rewrite: bool,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        self.record_expansions(simple);
        if simple.words.is_empty() {
            for assign in &simple.assigns {
                self.assign(assign, false);
            }
            return (None, false);
        }
        let words = walk::words(simple);
        let invoked = walk::invoked(&words);
        let Some(first) = invoked.first() else {
            return (None, false);
        };
        let name = expand::scalar(first, &self.progress.state).unwrap_or_else(|| first.clone());
        let rewrite = rewrite && simple.assigns.is_empty() && simple.redirects.is_empty();
        let args = &invoked[1..];
        let aliases_applied = invoked.len() == words.len() && self.alias_call(&name, args);
        self.record_command(&name, args, aliases_applied);
        let in_function = cx.mode == Mode::Function || self.progress.state.in_function();
        self.sticky.emulation_changed |= walk::sets_emulation(simple, in_function);
        let command = Known::parse(&name);
        self.alias_option(command, args);
        if let Some(helper) = Helper::parse(&name) {
            return match helper {
                Helper::CachedEval => rules::cached_eval(self, args, rewrite, cx),
                Helper::AddPath | Helper::AddPluginPath | Helper::AddPlugins | Helper::AddFpath => {
                    rules::helper(self, helper, args, rewrite)
                }
                Helper::OmzSource => rules::omz_source(self, args, rewrite, cx),
                Helper::Defer => (self.queue_source(args, rewrite, cx), false),
                Helper::HasCmd => (None, false),
            };
        }
        match command {
            Some(Known::Return) => {
                let table = self.progress.state.alias_table.clone();
                if let Some(exits) = self.progress.alias_exits.last_mut() {
                    exits.push(table);
                }
                (None, true)
            }
            Some(Known::Exit) => (None, true),
            Some(Known::Source) if simple.assigns.is_empty() => {
                rules::source(self, args, rewrite, cx)
            }
            Some(Known::Eval) => rules::eval(self, simple, args, rewrite, cx),
            Some(Known::Emulate) if cx.scope.startup => {
                self.progress.refusals.push(Declined::Emulate);
                (None, false)
            }
            Some(Known::Command) if args.first().is_some_and(|arg| arg == "rm") => {
                (rules::remove(invoked, rewrite), false)
            }
            Some(command @ (Known::Alias | Known::Unalias | Known::Disable | Known::Enable)) => {
                self.alias_command(command, args);
                if matches!(command, Known::Alias | Known::Unalias)
                    && self.progress.ledger.collecting().is_none()
                {
                    self.track_aliases(command, args);
                }
                (None, false)
            }
            Some(Known::Unset) => {
                let functions = args
                    .iter()
                    .any(|arg| arg.starts_with('-') && arg.contains('f'));
                for arg in args.iter().filter(|arg| !arg.starts_with('-')) {
                    if functions {
                        self.progress.state.functions.remove(arg);
                    } else {
                        self.progress.state.set(arg, Var::Unset);
                    }
                }
                (None, false)
            }
            Some(Known::Unfunction) => {
                for arg in args {
                    self.progress.state.functions.remove(arg);
                }
                (None, false)
            }
            Some(Known::Zstyle) => {
                let values: Vec<String> = args
                    .iter()
                    .filter_map(|arg| expand::scalar(arg, &self.progress.state))
                    .collect();
                if values.len() >= 2 && values[0].starts_with(":omz:") && values[1] == "aliases" {
                    self.progress.state.omz_alias_styles = true;
                }
                (None, false)
            }
            Some(command) if command.declares() => {
                self.declare(command, simple, args);
                (None, false)
            }
            _ => (None, false),
        }
    }

    fn track_aliases(&mut self, command: Known, args: &[String]) {
        let values: Vec<String> = args
            .iter()
            .filter_map(|arg| expand::scalar(arg, &self.progress.state))
            .collect();
        let flags: String = values
            .iter()
            .filter(|value| value.starts_with('-'))
            .flat_map(|value| value.chars().skip(1))
            .collect();
        let operands = values.iter().filter(|value| !value.starts_with(['-', '+']));
        match command {
            _ if flags.contains('s') => {}
            Known::Alias => self
                .progress
                .state
                .aliases
                .extend(operands.filter_map(|value| Some(value.split_once('=')?.0.to_string()))),
            _ if flags.contains(['a', 'm']) => self.progress.state.aliases.clear(),
            _ => operands.for_each(|name| {
                self.progress.state.aliases.remove(name);
            }),
        }
    }

    fn declare(&mut self, command: Known, simple: &Simple, args: &[String]) {
        let flags: String = args
            .iter()
            .filter(|arg| arg.starts_with(['-', '+']))
            .flat_map(|arg| arg.chars().skip(1))
            .collect();
        let global = flags.contains('g') || command == Known::Export;
        let local = command == Known::Local || (self.progress.state.in_function() && !global);
        let array = flags.contains('a') || flags.contains('A');
        let exported = match command {
            Known::Export => Some(true),
            _ => args
                .iter()
                .rev()
                .find_map(|arg| match arg.split_at_checked(1) {
                    Some(("-", flags)) if flags.contains('x') => Some(true),
                    Some(("+", flags)) if flags.contains('x') => Some(false),
                    _ => None,
                }),
        };
        for assign in &simple.assigns {
            self.assign(assign, local);
            if let Some(exported) = exported {
                self.progress.state.export(assign.name.text(), exported);
            }
        }
        for arg in args.iter().filter(|arg| !arg.starts_with(['-', '+'])) {
            match arg.split_once('=') {
                Some((variable, value)) => {
                    self.record_assign(variable, local);
                    if local {
                        self.progress.state.declare_local(variable);
                    }
                    let value = if value.starts_with('(') {
                        Var::Unknown
                    } else {
                        expand::scalar(value, &self.progress.state)
                            .map_or(Var::Unknown, Var::Scalar)
                    };
                    self.progress.state.set(variable, value);
                }
                None if local => {
                    self.progress.state.declare_local(arg);
                    self.progress.state.set(
                        arg,
                        if array {
                            Var::Array(Vec::new())
                        } else {
                            Var::Unset
                        },
                    );
                }
                None if array && self.progress.state.var(arg) == Var::Unset => {
                    self.progress.state.set(arg, Var::Array(Vec::new()));
                }
                None => {}
            }
            if let Some(exported) = exported {
                let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
                self.progress.state.export(name, exported);
            }
        }
    }

    fn assign(&mut self, assign: &Assign, local: bool) {
        let name = assign.name.text();
        self.record_assignment(assign, local);
        if local {
            self.progress.state.declare_local(name);
        }
        let value = match &assign.value {
            Value::Scalar(value) => {
                expand::scalar(value.text(), &self.progress.state).map(Var::Scalar)
            }
            Value::Array(values) => values
                .iter()
                .map(|value| expand::words(value.text(), &self.progress.state, Expand::Args))
                .collect::<Option<Vec<_>>>()
                .map(|values| Var::Array(values.concat())),
        };
        let next = match (value, assign.append) {
            (None, _) => Var::Unknown,
            (Some(value), false) => value,
            (Some(value), true) => append(self.progress.state.var(name), value),
        };
        self.progress.state.set(name, next);
    }
}

fn append(current: Var, value: Var) -> Var {
    match (current, value) {
        (Var::Unknown, _) | (_, Var::Unknown | Var::Unset) => Var::Unknown,
        (Var::Unset, value) => value,
        (Var::Scalar(current), Var::Scalar(value)) => Var::Scalar(current + &value),
        (Var::Array(mut current), Var::Array(value)) => {
            current.extend(value);
            Var::Array(current)
        }
        (Var::Array(mut current), Var::Scalar(value)) => {
            current.push(value);
            Var::Array(current)
        }
        (Var::Scalar(current), Var::Array(value)) => {
            let mut out = vec![current];
            out.extend(value);
            Var::Array(out)
        }
    }
}
