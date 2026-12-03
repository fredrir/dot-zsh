use std::path::Path;

use crate::syntax::{Command, Cond, Logic, Program, Sublist};

use super::Compiler;
use super::rules::Helper;
use crate::eval::expand::{self, Env, Opaque};
use crate::syntax::known::Known;
use crate::syntax::walk;

impl Compiler {
    pub(super) fn program_truth(&self, program: &Program, decide: Decide) -> Option<bool> {
        let [list] = program.lists.as_slice() else {
            return None;
        };
        if list.background {
            return None;
        }
        let mut node = &list.sublist;
        let mut status = self.pipe_truth(node, decide)?;
        while let Some((operator, next)) = &node.next {
            node = next;
            if (*operator == Logic::And) == status {
                status = self.pipe_truth(node, decide)?;
            }
        }
        Some(status)
    }

    fn pipe_truth(&self, node: &Sublist, decide: Decide) -> Option<bool> {
        if node.pipe.next.is_some() || node.coproc {
            return None;
        }
        self.truth(&node.pipe.command, decide)
            .map(|truth| truth != node.negated)
    }

    pub(super) fn truth(&self, cmd: &Command, decide: Decide) -> Option<bool> {
        match cmd {
            Command::Cond(cond) => self.cond(cond, decide),
            Command::Arith(expr) => {
                let (name, negated) = walk::command_test(expr.text())?;
                Some(self.progress.state.command(name)?.is_some() != negated)
            }
            Command::Simple(simple) if simple.assigns.is_empty() && simple.redirects.is_empty() => {
                let words = walk::words(simple);
                match words.as_slice() {
                    [word] => match Known::parse(word) {
                        Some(Known::True | Known::Colon) => Some(true),
                        Some(Known::False) => Some(false),
                        _ => None,
                    },
                    [word, name]
                        if Helper::parse(word) == Some(Helper::HasCmd)
                            && self.helper_matches(Helper::HasCmd) =>
                    {
                        let name = expand::scalar(name, self.env(decide))?;
                        Some(self.progress.state.command(&name)?.is_some())
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn cond(&self, cond: &Cond, decide: Decide) -> Option<bool> {
        let env = self.env(decide);
        match cond {
            Cond::Not(inner) => self.cond(inner, decide).map(|truth| !truth),
            Cond::And(left, right) => match self.cond(left, decide)? {
                false => Some(false),
                true => self.cond(right, decide),
            },
            Cond::Or(left, right) => match self.cond(left, decide)? {
                true => Some(true),
                false => self.cond(right, decide),
            },
            Cond::Unary(operator, operand) => {
                if decide == Decide::State
                    && let Some(truth) = self.shipped_test(operator.text(), operand.text())
                {
                    return Some(truth);
                }
                let value = expand::scalar(operand.text(), env)?;
                match operator.text() {
                    "-n" => Some(!value.is_empty()),
                    "-z" => Some(value.is_empty()),
                    _ if decide == Decide::Commands || !value.starts_with('/') => None,
                    "-e" | "-a" => Some(Path::new(&value).exists()),
                    "-f" => Some(Path::new(&value).is_file()),
                    "-d" => Some(Path::new(&value).is_dir()),
                    "-r" => Some(access(&value, nix::unistd::AccessFlags::R_OK)),
                    "-w" => Some(access(&value, nix::unistd::AccessFlags::W_OK)),
                    "-x" => Some(access(&value, nix::unistd::AccessFlags::X_OK)),
                    _ => None,
                }
            }
            Cond::Binary(left, operator, right) => {
                let operator = operator.text();
                if !matches!(operator, "==" | "=" | "!=") {
                    return None;
                }
                let left = expand::scalar(left.text(), env)?;
                let pattern = expand::pattern(right.text(), env)?;
                let options = glob::MatchOptions {
                    case_sensitive: true,
                    require_literal_separator: false,
                    require_literal_leading_dot: false,
                };
                Some(pattern.matches_with(&left, options) == (operator != "!="))
            }
            Cond::Regex(..) | Cond::Module(..) => None,
        }
    }

    fn env(&self, decide: Decide) -> &dyn Env {
        match decide {
            Decide::State => &self.progress.state,
            Decide::Commands => &Opaque,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Decide {
    State,
    Commands,
}

fn access(path: &str, mode: nix::unistd::AccessFlags) -> bool {
    nix::unistd::access(path, mode).is_ok()
}
