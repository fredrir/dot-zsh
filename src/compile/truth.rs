use std::path::Path;

use crate::syntax::{Command, Cond, List, Logic, Operation, Part, Program, Simple, Sublist, Word};

use super::Compiler;
use super::rules::{self, Helper};
use crate::eval::expand::{self, Env, Opaque, Var};
use crate::eval::options::Opt;
use crate::exec::observe;
use crate::exec::probe;
use crate::syntax::known::Known;
use crate::syntax::script;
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

    pub(super) fn pipe_truth(&self, node: &Sublist, decide: Decide) -> Option<bool> {
        if node.pipe.next.is_some() || node.coproc {
            return None;
        }
        self.truth(&node.pipe.command, decide)
            .map(|truth| truth != node.negated)
    }

    pub(super) fn truth(&self, cmd: &Command, decide: Decide) -> Option<bool> {
        match cmd {
            Command::Cond(cond) => self.cond(cond, decide),
            Command::Arith(expr) => self.arithmetic_truth(expr.text(), decide),
            // a load is known for what follows it and is never a test to cut: it has to run
            Command::Simple(simple)
                if simple.assigns.is_empty()
                    && simple.redirects.iter().all(rules::discards_stderr)
                    && let Some(module) = zmodload_module(simple) =>
            {
                let loads = self.sticky.modules.get(&module).copied();
                loads.filter(|_| decide == Decide::State)
            }
            Command::Simple(simple) if simple.assigns.is_empty() && simple.redirects.is_empty() => {
                let words = &simple.words;
                match words.as_slice() {
                    [word] => match Known::parse(word.text()) {
                        Some(Known::True | Known::Colon) => Some(true),
                        Some(Known::False) => Some(false),
                        _ => None,
                    },
                    [word, name]
                        if Helper::parse(word.text()) == Some(Helper::HasCmd)
                            && self.helper_matches(Helper::HasCmd) =>
                    {
                        let name = expand::arg(name, self.env(decide))?;
                        self.is_command(&name, decide)
                    }
                    [test, operator, operand, close]
                        if test.text() == "["
                            && close.text() == "]"
                            && matches!(operator.text(), "-n" | "-z") =>
                    {
                        self.one_word_filled("[", operand, decide)
                            .map(|filled| filled == (operator.text() == "-n"))
                    }
                    [test, operator, operand]
                        if test.text() == "test" && matches!(operator.text(), "-n" | "-z") =>
                    {
                        self.one_word_filled("test", operand, decide)
                            .map(|filled| filled == (operator.text() == "-n"))
                    }
                    [test, operand] if test.text() == "test" => {
                        self.lone_word_filled("test", operand, decide)
                    }
                    [test, operand, close] if test.text() == "[" && close.text() == "]" => {
                        self.lone_word_filled("[", operand, decide)
                    }
                    [test, left, operator, right, close]
                        if test.text() == "["
                            && close.text() == "]"
                            && matches!(operator.text(), "=" | "==" | "!=") =>
                    {
                        let name = expand::arg(right, &Opaque);
                        self.caller_is(left.text(), name, decide)
                            .map(|truth| truth == (operator.text() != "!="))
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
                    && let Some(truth) = self.shipped_test(operator.text(), operand)
                {
                    return Some(truth);
                }
                if decide == Decide::State
                    && matches!(operator.text(), "-n" | "-z")
                    && self.set_by_zsh(operand)
                {
                    return Some(operator.text() == "-n");
                }
                let value = expand::scalar(operand, env)?;
                match operator.text() {
                    "-n" => Some(!value.is_empty()),
                    "-z" => Some(value.is_empty()),
                    _ if decide == Decide::Commands || !value.starts_with('/') => None,
                    "-e" | "-a" => Some(observe::exists(Path::new(&value))),
                    "-f" => Some(observe::is_file(Path::new(&value))),
                    "-d" => Some(observe::is_dir(Path::new(&value))),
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
                let name = expand::scalar(right, &Opaque);
                if let Some(truth) = self.caller_is(left.text(), name, decide) {
                    return Some(truth == (operator != "!="));
                }
                let left = match expand::scalar(left, env) {
                    Some(left) => left,
                    None if decide == Decide::State => self.mode_printed(left)?.to_string(),
                    None => return None,
                };
                let pattern = expand::pattern(right, env)?;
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

    // at startup `$funcstack[1]` is a path, `(anon)`, `(eval)`, a bundle wrapper or a function a call runs
    // `[` drops a word that expands to nothing, and then tests its operator instead
    fn one_word_filled(&self, test: &str, operand: &Word, decide: Decide) -> Option<bool> {
        let state = &self.progress.state;
        if decide == Decide::Commands || self.test_shadowed(test) {
            return None;
        }
        if self.set_by_zsh(operand) {
            return Some(true);
        }
        match expand::words(operand, state)?.as_slice() {
            [value] => Some(!value.is_empty()),
            _ => None,
        }
    }

    // `test word` and `[ word ]` ask whether the word is filled, and no word at all is not;
    // a word that may be read as an operator is left to zsh
    fn lone_word_filled(&self, test: &str, operand: &Word, decide: Decide) -> Option<bool> {
        let state = &self.progress.state;
        if decide == Decide::Commands || self.test_shadowed(test) {
            return None;
        }
        if self.set_by_zsh(operand) {
            return Some(true);
        }
        match expand::words(operand, state)?.as_slice() {
            [] => Some(false),
            [value] if !value.starts_with(['-', '!', '(', '=']) => Some(!value.is_empty()),
            _ => None,
        }
    }

    // a function or an alias of the name is what the word runs
    fn test_shadowed(&self, test: &str) -> bool {
        let state = &self.progress.state;
        state.functions.contains_key(test)
            || state.opaque(test, false)
            || state.alias_table.may_name(test)
    }

    // zsh starts with its version in `ZSH_VERSION`, and only an assignment empties it
    fn set_by_zsh(&self, operand: &Word) -> bool {
        let Some(parts) = operand.parts() else {
            return false;
        };
        let param = match parts.list.as_slice() {
            [Part::Param(param)] => param,
            [Part::Double(inner)] => match inner.as_slice() {
                [Part::Param(param)] => param,
                _ => return false,
            },
            _ => return false,
        };
        let plain = match &param.operation {
            Operation::None => true,
            Operation::Default { word, .. } => word
                .iter()
                .all(|part| matches!(part, Part::Text { text, .. } if text.is_empty())),
            _ => false,
        };
        plain
            && param.subscript.is_none()
            && NEVER_EMPTY.contains(&param.name.as_str())
            && self.progress.state.untouched(&param.name)
    }

    fn caller_is(&self, left: &str, name: Option<String>, decide: Decide) -> Option<bool> {
        let unquoted = left.trim_matches('"');
        if decide == Decide::Commands || !matches!(unquoted, "$funcstack[1]" | "${funcstack[1]}") {
            return None;
        }
        let name = name?;
        let possible = name.contains('/')
            || name.starts_with("__dz")
            || matches!(name.as_str(), "(anon)" | "(eval)")
            || self.sticky.calls.contains(&name);
        (!possible).then_some(false)
    }

    fn env(&self, decide: Decide) -> &dyn Env {
        match decide {
            Decide::State => &self.progress.state,
            Decide::Commands => &Opaque,
        }
    }

    fn arithmetic_truth(&self, expr: &str, decide: Decide) -> Option<bool> {
        let expr = expr.trim();
        if binds_looser(expr) {
            return None;
        }
        for operator in ["||", "&&"] {
            if let Some((left, right)) = split_at_last_top_level(expr, operator) {
                let left = self.arithmetic_truth(left, decide);
                return match (operator, left) {
                    ("||", Some(true)) => Some(true),
                    ("&&", Some(false)) => Some(false),
                    _ => match (left, self.arithmetic_truth(right, decide)) {
                        (Some(_), right) => right,
                        (None, Some(right)) if right == (operator == "||") => Some(right),
                        (None, _) => None,
                    },
                };
            }
        }
        if let Some(inner) = expr.strip_prefix('!') {
            return self.arithmetic_truth(inner, decide).map(|truth| !truth);
        }
        if let Some(inner) = expr
            .strip_prefix('(')
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return self.arithmetic_truth(inner, decide);
        }
        if let Some(name) = set_test(expr) {
            return self.is_set(name, decide);
        }
        if let Some(name) = function_test(expr) {
            let state = &self.progress.state;
            return match () {
                () if decide == Decide::Commands => None,
                () if self.sticky.modules.get(PARAMETER) != Some(&true) => None,
                () if state.functions.contains_key(name) || state.opaque(name, true) => Some(true),
                () if state.opaque(name, false) => None,
                () => Some(false),
            };
        }
        if let Some(name) = command_test_expansion(expr) {
            let name = expand::scalar(&script::word(name), self.env(decide))?;
            return self.is_command(&name, decide);
        }
        if let Some(number) = self.number(expr, decide) {
            return Some(number);
        }
        let (name, negated) = walk::command_test(expr)?;
        Some(self.is_command(name, decide)? != negated)
    }

    // `$+commands[name]` is not a subscript with `ksh_arrays` on, and arithmetic refuses it
    // and a test that is cut out no longer fills the table of commands
    fn is_command(&self, name: &str, decide: Decide) -> Option<bool> {
        let state = &self.progress.state;
        let subscripts = state.options.get(Opt::KshArrays) == Some(false);
        let cut = decide == Decide::Commands && self.sticky.table_shown;
        state.lists(name).filter(|_| subscripts && !cut)
    }

    // one `${...}` expansion whose value is a decimal number: no name to assign, no operator to apply
    fn number(&self, expr: &str, decide: Decide) -> Option<bool> {
        let word = script::word(expr);
        let whole = matches!(word.parts()?.list.as_slice(), [Part::Param(param)] if param.braced);
        if !whole || decide == Decide::Commands {
            return None;
        }
        let value = expand::scalar(&word, self.env(decide))?;
        let decimal = !value.starts_with('0')
            && (1..=MAX_DIGITS).contains(&value.len())
            && value.bytes().all(|byte| byte.is_ascii_digit());
        (decimal || value == "0").then_some(decimal)
    }

    // the parameters zsh/parameter provides are set wherever the build's zsh loads it
    fn is_set(&self, name: &str, decide: Decide) -> Option<bool> {
        let provided =
            PARAMETER_MODULE.contains(&name) && self.sticky.modules.get(PARAMETER) == Some(&true);
        match self.env(decide).var(name) {
            _ if provided => Some(true),
            Var::Unknown => None,
            Var::Unset => Some(false),
            Var::Scalar(_) | Var::Array(_) => Some(true),
        }
    }

    pub(super) fn probe_modules(&mut self, lists: &[List]) {
        let Some(zsh) = self.inputs.zsh().map(Path::to_path_buf) else {
            return;
        };
        let mut wanted = Vec::new();
        for (_, command) in walk::commands(lists) {
            match command {
                Command::Simple(simple) => wanted.extend(zmodload_module(simple)),
                Command::Arith(expr) => {
                    let provided = PARAMETER_MODULE
                        .iter()
                        .any(|name| expr.text().contains(&format!("+{name}")));
                    wanted.extend(provided.then(|| PARAMETER.to_string()));
                }
                _ => {}
            }
        }
        for module in wanted {
            if !self.sticky.modules.contains_key(&module) {
                let loads = probe::loads_module(&zsh, &module, &mut self.folder);
                self.sticky.modules.insert(module, loads);
            }
        }
    }
}

const PARAMETER: &str = "zsh/parameter";

const NEVER_EMPTY: [&str; 1] = ["ZSH_VERSION"];

// digits zsh reads as one integer, whatever its integer width
const MAX_DIGITS: usize = 18;

const PARAMETER_MODULE: &[&str] = &[
    "aliases",
    "builtins",
    "commands",
    "dirstack",
    "dis_aliases",
    "dis_builtins",
    "dis_functions",
    "dis_functions_source",
    "dis_galiases",
    "dis_patchars",
    "dis_reswords",
    "dis_saliases",
    "funcfiletrace",
    "funcsourcetrace",
    "funcstack",
    "functions",
    "functions_source",
    "functrace",
    "galiases",
    "history",
    "historywords",
    "jobdirs",
    "jobstates",
    "jobtexts",
    "modules",
    "nameddirs",
    "options",
    "parameters",
    "patchars",
    "reswords",
    "saliases",
    "userdirs",
    "usergroups",
];

// An operator zsh applies after `||` and `&&`, outside every bracket: `,`,
// `? :`, `^^` or an assignment. The expression is then not its parts at `||`
// and `&&`, and the build does not decide it.
fn binds_looser(expr: &str) -> bool {
    let bytes = expr.as_bytes();
    let mut depth = 0usize;
    bytes.iter().enumerate().any(|(at, byte)| {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        let before = at.checked_sub(1).and_then(|at| bytes.get(at));
        let after = bytes.get(at + 1);
        depth == 0
            && match byte {
                b',' | b'?' | b':' => true,
                b'^' => after == Some(&b'^'),
                b'=' => !matches!(before, Some(b'=' | b'!' | b'<' | b'>')) && after != Some(&b'='),
                _ => false,
            }
    })
}

fn split_at_last_top_level<'a>(expr: &'a str, operator: &str) -> Option<(&'a str, &'a str)> {
    let mut depth = 0usize;
    let mut found = None;
    for (at, c) in expr.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 && expr[at..].starts_with(operator) => found = Some(at),
            _ => {}
        }
    }
    let at = found?;
    Some((&expr[..at], &expr[at + operator.len()..]))
}

fn command_test_expansion(expr: &str) -> Option<&str> {
    let word = expr
        .strip_prefix("$+commands[")
        .and_then(|rest| rest.strip_suffix(']'))
        .or_else(|| {
            expr.strip_prefix("${+commands[")
                .and_then(|rest| rest.strip_suffix("]}"))
        })?;
    (word.starts_with('$') && !word.contains(['[', ']', '`'])).then_some(word)
}

fn function_test(expr: &str) -> Option<&str> {
    let name = expr
        .strip_prefix("$+functions[")
        .and_then(|rest| rest.strip_suffix(']'))
        .or_else(|| {
            expr.strip_prefix("${+functions[")
                .and_then(|rest| rest.strip_suffix("]}"))
        })?;
    let plain = !name.is_empty() && !name.contains(['$', '"', '\'', '`']);
    plain.then_some(name)
}

fn set_test(expr: &str) -> Option<&str> {
    let expr = expr.trim();
    let name = expr
        .strip_prefix("${+")
        .and_then(|rest| rest.strip_suffix('}'))
        .or_else(|| expr.strip_prefix("$+"))?;
    let plain = !name.is_empty() && name.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric());
    plain.then_some(name)
}

/// Whether the command does something besides giving a status the build knows.
pub(super) fn acts(command: &Command) -> bool {
    matches!(command, Command::Simple(simple) if zmodload_module(simple).is_some())
}

fn zmodload_module(simple: &Simple) -> Option<String> {
    let [command, module] = simple.words.as_slice() else {
        return None;
    };
    let command = expand::arg(command, &Opaque)?;
    let module = expand::arg(module, &Opaque).filter(|module| !module.starts_with(['-', '+']))?;
    (command == "zmodload").then_some(module)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Decide {
    State,
    Commands,
}

fn access(path: &str, mode: nix::unistd::AccessFlags) -> bool {
    observe::access(Path::new(path), mode)
}
