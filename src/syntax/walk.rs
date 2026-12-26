//! Questions about parsed statements that do not depend on build state.

use std::ops::Range;

use super::known::Known;
use super::quote::unquoted;
use super::tree::{
    Command, Flow, ForList, List, Pipe, Simple, Sublist, Value, Word, simple_words,
    words_outside_functions,
};

pub(crate) fn words(simple: &Simple) -> Vec<String> {
    simple
        .words
        .iter()
        .map(|word| word.text().to_string())
        .collect()
}

const MODIFIERS: &[&str] = &["-", "builtin", "noglob"];

// `command` and `exec` stay commands of their own: the first runs no function or builtin, the second ends the shell
pub(crate) fn modifier(word: &str) -> bool {
    unquoted(word).is_some_and(|word| MODIFIERS.contains(&word.as_str()))
}

// a word zsh has expanded to `value`
pub(crate) fn modifies(value: &str) -> bool {
    MODIFIERS.contains(&value)
}

pub(crate) fn invoked<S: AsRef<str>>(words: &[S]) -> &[S] {
    let modifiers = words
        .iter()
        .take_while(|word| modifier(word.as_ref()))
        .count();
    &words[modifiers..]
}

pub(crate) fn named(word: &str) -> Option<Known> {
    Known::parse(&unquoted(word)?)
}

pub(crate) fn command_words(simple: &Simple) -> Vec<String> {
    invoked(&words(simple))
        .iter()
        .map(|word| unquoted(word).unwrap_or_else(|| word.clone()))
        .collect()
}

pub(crate) fn sole(list: &List) -> Option<&Command> {
    if list.background || list.sublist.next.is_some() || list.sublist.negated {
        return None;
    }
    let pipe = &list.sublist.pipe;
    pipe.next.is_none().then_some(&pipe.command)
}

pub(crate) fn sole_simple(list: &List) -> Option<&Simple> {
    match sole(list)? {
        Command::Simple(simple) => Some(simple),
        _ => None,
    }
}

fn pipes(list: &List) -> Vec<&Pipe> {
    sublist_pipes(&list.sublist)
}

fn sublist_pipes(sublist: &Sublist) -> Vec<&Pipe> {
    let mut out = Vec::new();
    let mut sublist = Some(sublist);
    while let Some(current) = sublist {
        let mut pipe = Some(&current.pipe);
        while let Some(stage) = pipe {
            out.push(stage);
            pipe = stage.next.as_deref();
        }
        sublist = current.next.as_ref().map(|(_, next)| next.as_ref());
    }
    out
}

pub(crate) fn commands(lists: &[List]) -> Vec<(usize, &Command)> {
    let mut out = Vec::new();
    visit(lists, 0, &mut out);
    out
}

fn visit<'a>(lists: &'a [List], depth: usize, out: &mut Vec<(usize, &'a Command)>) {
    for list in lists {
        for pipe in pipes(list) {
            command(&pipe.command, depth, out);
        }
    }
}

fn command<'a>(cmd: &'a Command, depth: usize, out: &mut Vec<(usize, &'a Command)>) {
    out.push((depth, cmd));
    match cmd {
        Command::Group(body) => visit(&body.lists, depth, out),
        Command::For(node) => visit(&node.body.lists, depth + 1, out),
        Command::While(node) => {
            visit(&node.cond.lists, depth, out);
            visit(&node.body.lists, depth + 1, out);
        }
        Command::Repeat(node) => visit(&node.body.lists, depth + 1, out),
        Command::If(node) => {
            visit(&node.cond.lists, depth, out);
            visit(&node.then.lists, depth, out);
            for (cond, body) in &node.elif {
                visit(&cond.lists, depth, out);
                visit(&body.lists, depth, out);
            }
            if let Some(body) = &node.else_ {
                visit(&body.lists, depth, out);
            }
        }
        Command::Case(node) => node
            .arms
            .iter()
            .for_each(|arm| visit(&arm.body.lists, depth, out)),
        Command::Try(node) => {
            visit(&node.body.lists, depth, out);
            visit(&node.always.lists, depth, out);
        }
        Command::Redirected(inner, _) => command(inner, depth, out),
        Command::Time(Some(timed)) => {
            for pipe in sublist_pipes(timed) {
                command(&pipe.command, depth, out);
            }
        }
        _ => {}
    }
}

/// The words of a simple command: its assignments, arguments and redirections.
pub(crate) fn parts(simple: &Simple) -> Vec<&Word> {
    let mut out = Vec::new();
    simple_words(simple, &mut |word| out.push(word));
    out
}

/// Every simple command of the lists, those of function bodies and subshells
/// too; not those inside a command or process substitution.
pub(crate) fn simples(lists: &[List]) -> Vec<&Simple> {
    let mut out = Vec::new();
    for command in every_command(lists) {
        if let Command::Simple(simple) = command {
            out.push(simple);
        }
    }
    out
}

/// Whether the text defines a function under a word zsh reserves, as
/// `else () { ... }` would. zsh reads no such definition: there the word is
/// the reserved one and the function has no name.
pub(crate) fn defines_reserved_word(lists: &[List]) -> bool {
    const RESERVED: &[&str] = &[
        "then",
        "else",
        "elif",
        "fi",
        "do",
        "done",
        "esac",
        "end",
        "if",
        "while",
        "until",
        "for",
        "foreach",
        "case",
        "select",
        "repeat",
        "time",
        "coproc",
        "nocorrect",
        "function",
        "{",
        "}",
        "!",
        "[[",
    ];
    every_command(lists)
        .into_iter()
        .any(|command| match command {
            Command::Function(node) => {
                let mut names = node.names.iter();
                names.any(|name| RESERVED.contains(&name.text()))
            }
            _ => false,
        })
}

fn every_command(lists: &[List]) -> Vec<&Command> {
    let mut out = Vec::new();
    gather(lists, &mut out);
    out
}

fn gather<'a>(lists: &'a [List], out: &mut Vec<&'a Command>) {
    for pipe in lists.iter().flat_map(pipes) {
        gather_command(&pipe.command, out);
    }
}

fn gather_command<'a>(cmd: &'a Command, out: &mut Vec<&'a Command>) {
    out.push(cmd);
    match cmd {
        Command::Subshell(body) | Command::Group(body) => gather(&body.lists, out),
        Command::For(node) => gather(&node.body.lists, out),
        Command::Repeat(node) => gather(&node.body.lists, out),
        Command::Function(node) => gather(&node.body.lists, out),
        Command::While(node) => {
            gather(&node.cond.lists, out);
            gather(&node.body.lists, out);
        }
        Command::If(node) => {
            gather(&node.cond.lists, out);
            gather(&node.then.lists, out);
            for (cond, body) in &node.elif {
                gather(&cond.lists, out);
                gather(&body.lists, out);
            }
            if let Some(body) = &node.else_ {
                gather(&body.lists, out);
            }
        }
        Command::Case(node) => node
            .arms
            .iter()
            .for_each(|arm| gather(&arm.body.lists, out)),
        Command::Try(node) => {
            gather(&node.body.lists, out);
            gather(&node.always.lists, out);
        }
        Command::Redirected(inner, _) => gather_command(inner, out),
        Command::Time(Some(timed)) => {
            for pipe in sublist_pipes(timed) {
                gather_command(&pipe.command, out);
            }
        }
        Command::Simple(_) | Command::Time(None) | Command::Cond(_) | Command::Arith(_) => {}
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Return {
    pub depth: Option<usize>,
    pub argument: Option<String>,
    pub range: Range<usize>,
}

pub(crate) fn returns(lists: &[List]) -> Option<Vec<Return>> {
    let mut out = Vec::new();
    returns_in(lists, Some(0), &mut out)?;
    Some(out)
}

pub(crate) fn file_returns(lists: &[List]) -> Option<usize> {
    returns(lists).map(|found| found.iter().filter(|site| site.depth.is_some()).count())
}

fn returns_in(lists: &[List], depth: Option<usize>, out: &mut Vec<Return>) -> Option<()> {
    for list in lists {
        for pipe in pipes(list) {
            returns_command(&pipe.command, depth, out)?;
        }
    }
    Some(())
}

fn returns_command(cmd: &Command, depth: Option<usize>, out: &mut Vec<Return>) -> Option<()> {
    let deeper = depth.map(|depth| depth + 1);
    match cmd {
        Command::Simple(simple) => {
            if let Some(control) = simple
                .control
                .as_ref()
                .filter(|control| control.flow == Flow::Return)
            {
                let words = words(simple);
                let words = invoked(&words);
                if words.len() > 2 || !simple.redirects.is_empty() {
                    return None;
                }
                out.push(Return {
                    depth,
                    argument: words.get(1).cloned(),
                    range: control.span.clone(),
                });
            }
        }
        Command::Subshell(body) if depth.is_some() && controls(&body.lists, &[Flow::Return]) => {
            return None;
        }
        Command::Subshell(body) => returns_in(&body.lists, None, out)?,
        Command::Group(body) => returns_in(&body.lists, depth, out)?,
        Command::Function(node) => returns_in(&node.body.lists, None, out)?,
        Command::For(node) => returns_in(&node.body.lists, deeper, out)?,
        Command::While(node) => {
            returns_in(&node.cond.lists, depth, out)?;
            returns_in(&node.body.lists, deeper, out)?;
        }
        Command::Repeat(node) => returns_in(&node.body.lists, deeper, out)?,
        Command::If(node) => {
            returns_in(&node.cond.lists, depth, out)?;
            returns_in(&node.then.lists, depth, out)?;
            for (cond, body) in &node.elif {
                returns_in(&cond.lists, depth, out)?;
                returns_in(&body.lists, depth, out)?;
            }
            if let Some(body) = &node.else_ {
                returns_in(&body.lists, depth, out)?;
            }
        }
        Command::Case(node) => {
            for arm in &node.arms {
                returns_in(&arm.body.lists, depth, out)?;
            }
        }
        Command::Try(node) => {
            returns_in(&node.body.lists, depth, out)?;
            returns_in(&node.always.lists, depth, out)?;
        }
        Command::Redirected(inner, _) => returns_command(inner, depth, out)?,
        Command::Time(Some(timed)) => {
            for pipe in sublist_pipes(timed) {
                returns_command(&pipe.command, depth, out)?;
            }
        }
        _ => {}
    }
    Some(())
}

pub(crate) fn ends_shell(simple: &Simple) -> bool {
    simple
        .control
        .as_ref()
        .is_some_and(|control| matches!(control.flow, Flow::Exit | Flow::Exec))
}

pub(crate) fn controls(lists: &[List], flows: &[Flow]) -> bool {
    commands(lists)
        .into_iter()
        .any(|(_, command)| match command {
            Command::Simple(simple) => simple
                .control
                .as_ref()
                .is_some_and(|control| flows.contains(&control.flow)),
            Command::Subshell(body) => controls(&body.lists, flows),
            _ => false,
        })
}

pub(crate) fn runs(lists: &[List], builtins: &[&str]) -> bool {
    commands(lists)
        .into_iter()
        .any(|(_, command)| match command {
            Command::Simple(simple) => match command_words(simple).split_first() {
                Some((name, _)) if builtins.contains(&name.as_str()) => true,
                Some((name, args)) => {
                    Known::parse(name) == Some(Known::Eval)
                        && args
                            .iter()
                            .any(|arg| builtins.iter().any(|builtin| arg.contains(builtin)))
                }
                None => false,
            },
            Command::Subshell(body) => runs(&body.lists, builtins),
            _ => false,
        })
}

pub(crate) fn mentions(simple: &Simple, needle: &str) -> bool {
    let mut found = false;
    simple_words(simple, &mut |word| {
        found |= word.text().contains(needle);
    });
    found
}

pub(crate) fn function_names(lists: &[List]) -> Vec<String> {
    commands(lists)
        .into_iter()
        .filter_map(|(_, command)| match command {
            Command::Function(node) if !node.is_anonymous() => Some(
                node.names
                    .iter()
                    .map(|name| name.text().to_string())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect()
}

pub(crate) fn defines_with_keyword(line: &str, name: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    words
        .windows(2)
        .any(|pair| pair[0] == "function" && pair[1].split(['(', '{']).next() == Some(name))
}

pub(crate) fn declared_names(text: &str) -> Vec<String> {
    let is_name = |name: &str| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.' | '+'))
    };
    text.lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let name = match line.strip_prefix("function ") {
                Some(rest) => rest.split(['(', ' ', '{']).next()?,
                None => line.split_once("()")?.0.trim_end(),
            };
            is_name(name).then(|| name.to_string())
        })
        .collect()
}

pub(crate) fn contains_function(lists: &[List]) -> bool {
    commands(lists)
        .into_iter()
        .any(|(_, command)| matches!(command, Command::Function(_)))
}

pub(crate) fn contains_loop_control(lists: &[List]) -> bool {
    runs(lists, &["break", "continue", "return"])
}

pub(crate) fn command_test(expr: &str) -> Option<(&str, bool)> {
    let expr = expr.trim();
    let (expr, negated) = match expr.strip_prefix('!') {
        Some(rest) => (rest.trim_start(), true),
        None => (expr, false),
    };
    let name = expr
        .strip_prefix("$+commands[")
        .and_then(|rest| rest.strip_suffix(']'))
        .or_else(|| {
            expr.strip_prefix("${+commands[")
                .and_then(|rest| rest.strip_suffix("]}"))
        })?;
    let plain = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'+'));
    plain.then_some((name, negated))
}

fn known_command(simple: &Simple) -> Option<(Known, Vec<String>)> {
    let mut words = command_words(simple).into_iter();
    let command = Known::parse(&words.next()?)?;
    Some((command, words.collect()))
}

pub(crate) fn sets_emulation(simple: &Simple, in_function: bool) -> bool {
    match known_command(simple) {
        Some((Known::Emulate, args)) => changes_emulation(&args, in_function),
        Some((Known::Eval, args)) => args.iter().any(|arg| arg.contains("emulate")),
        _ => false,
    }
}

fn changes_emulation(args: &[String], in_function: bool) -> bool {
    let local = args
        .iter()
        .any(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains('L'));
    let command = args.iter().any(|arg| arg == "-c");
    let mut rest = args.iter();
    let mut mode = None;
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "-o" | "+o" => {
                rest.next();
            }
            flag if flag.starts_with(['-', '+']) => {}
            word => {
                mode = Some(word);
                break;
            }
        }
    }
    mode.is_some_and(|mode| mode != "zsh") && !command && !(local && in_function)
}

/// Whether a statement outside every function body has `emulate` run code,
/// which runs with the `$0` of the file the statement stands in.
pub(crate) fn emulates_code(lists: &[List]) -> bool {
    commands(lists)
        .into_iter()
        .any(|(_, command)| match command {
            Command::Simple(simple) => matches!(
                known_command(simple),
                Some((Known::Emulate, args)) if args.iter().any(|arg| arg == "-c")
            ),
            _ => false,
        })
}

pub(crate) fn changes_emulation_in(lists: &[List], in_function: bool) -> bool {
    commands(lists)
        .into_iter()
        .any(|(_, command)| match command {
            Command::Simple(simple) => sets_emulation(simple, in_function),
            Command::Function(node) => changes_emulation_in(&node.body.lists, true),
            _ => false,
        })
}

// LOCAL_OPTIONS is on when the function returns; only statements that always run count
pub(crate) fn sets_local_options(lists: &[List]) -> bool {
    local_options_after(lists, false)
}

fn local_options_after(lists: &[List], mut on: bool) -> bool {
    for list in lists {
        on = match sole(list) {
            Some(Command::Simple(simple)) => switches_local_options(simple).unwrap_or(on),
            Some(Command::Group(body)) => local_options_after(&body.lists, on),
            Some(Command::Try(node)) => local_options_after(
                &node.always.lists,
                local_options_after(&node.body.lists, on),
            ),
            _ => on,
        };
    }
    on
}

fn switches_local_options(simple: &Simple) -> Option<bool> {
    if simple.words.is_empty() {
        return simple.assigns.iter().rev().find_map(|assign| {
            let key = assign
                .name
                .text()
                .strip_prefix("options[")?
                .strip_suffix(']')?;
            let Value::Scalar(value) = &assign.value else {
                return None;
            };
            (normalized(&unquoted(key)?) == "localoptions").then_some(())?;
            match unquoted(value.text())?.as_str() {
                "on" => Some(true),
                _ => Some(false),
            }
        });
    }
    let (command, args) = known_command(simple)?;
    match command {
        Known::Setopt => option_switch(&args, true, true),
        Known::Unsetopt => option_switch(&args, false, true),
        Known::Set => option_switch(&args, true, false),
        Known::Emulate => emulated_local_options(&args),
        _ => None,
    }
}

fn option_switch(args: &[String], on: bool, names: bool) -> Option<bool> {
    let mut found = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let (name, on) = match arg.as_str() {
            "-o" => (rest.next()?.as_str(), on),
            "+o" => (rest.next()?.as_str(), !on),
            "-m" if names => return Some(false),
            flag if flag.starts_with(['-', '+']) => continue,
            name if names => (name, on),
            _ => continue,
        };
        match normalized(name).as_str() {
            "localoptions" => found = Some(on),
            "nolocaloptions" => found = Some(!on),
            _ => {}
        }
    }
    found
}

fn emulated_local_options(args: &[String]) -> Option<bool> {
    let mode = args
        .iter()
        .position(|arg| arg == "--" || !(arg.len() > 1 && arg.starts_with('-')))?;
    let flags: String = args[..mode]
        .iter()
        .flat_map(|arg| arg.chars().skip(1))
        .collect();
    let after = &args[mode + 1..];
    if args[mode] == "--" || flags.contains(['l', 'c']) || after.iter().any(|arg| arg == "-c") {
        return None;
    }
    option_switch(after, true, false).or(Some(flags.contains('L')))
}

fn normalized(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

const LOCAL_OPTIONS: &[&str] = &["localoptions", "localpatterns", "localtraps"];

// the names zsh takes for another option, and whether they turn it on
const OPTION_ALIASES: &[(&str, &str, bool)] = &[
    ("braceexpand", "ignorebraces", false),
    ("dotglob", "globdots", true),
    ("hashall", "hashcmds", true),
    ("histappend", "appendhistory", true),
    ("histexpand", "banghist", true),
    ("log", "histnofunctions", false),
    ("mailwarn", "mailwarning", true),
    ("onecmd", "singlecommand", true),
    ("physical", "chaselinks", true),
    ("promptvars", "promptsubst", true),
    ("stdin", "shinstdin", true),
    ("trackall", "hashcmds", true),
];

// the option a word names whatever its case, underscores, `no` or alias, and whether it means on
pub(crate) fn option_sense(word: &str) -> (String, bool) {
    let name = normalized(word);
    let (name, on) = match name.strip_prefix("no") {
        Some(rest) if !matches!(name.as_str(), "nomatch" | "notify") => (rest.to_string(), false),
        _ => (name, true),
    };
    match OPTION_ALIASES.iter().find(|(alias, _, _)| *alias == name) {
        Some((_, option, same)) => ((*option).to_string(), on == *same),
        None => (name, on),
    }
}

// `nomatch` and `notify` are names of their own, not `match` and `tify` turned off
pub(crate) fn option_name(name: &str) -> String {
    option_sense(name).0
}

pub(crate) fn local_option(arg: &str) -> bool {
    LOCAL_OPTIONS.contains(&option_name(arg).as_str())
}

// the code these statements run in subshells of their own: substitutions outside function bodies
pub(crate) fn forked(lists: &[List]) -> Vec<&[List]> {
    let mut out = Vec::new();
    super::tree::words_outside_functions(lists, &mut |word| {
        let expansions = word.expansions();
        let substituted = expansions.substitutions.iter().map(|found| &found.body);
        out.extend(
            substituted
                .chain(&expansions.processes)
                .map(|program| program.lists.as_slice()),
        );
    });
    out
}

/// The words outside function bodies that run code of their own: one holding a substitution,
/// and one that begins `=(`, which the parser leaves a word.
pub(crate) fn forking(lists: &[List]) -> Vec<&Word> {
    let mut out = Vec::new();
    super::tree::words_outside_functions(lists, &mut |word| {
        let expansions = word.expansions();
        let forks = !expansions.substitutions.is_empty() || !expansions.processes.is_empty();
        if forks || word.text().starts_with("=(") {
            out.push(word);
        }
    });
    out
}

/// How many words, those of function bodies among them, are written as `text`.
pub(crate) fn written(lists: &[List], text: &str) -> usize {
    let mut count = 0;
    super::tree::all_words(lists, &mut |word| count += usize::from(word.text() == text));
    count
}

pub(crate) fn any_word(lists: &[List], test: &dyn Fn(&str) -> bool) -> bool {
    let mut found = false;
    super::tree::all_words(lists, &mut |word| found |= test(word.text()));
    found
}

/// Whether a word of a simple command passes the test: one it assigns, one
/// of its arguments, or what it redirects to. The text of a here-document is
/// not such a word.
pub(crate) fn command_word(lists: &[List], test: &dyn Fn(&str) -> bool) -> bool {
    simples(lists).into_iter().any(|simple| {
        let assigned = simple
            .assigns
            .iter()
            .flat_map(|assign| match &assign.value {
                Value::Scalar(word) => std::slice::from_ref(word),
                Value::Array(words) => words.as_slice(),
            });
        let targets = simple.redirects.iter().map(|redirect| &redirect.target);
        let mut words = assigned.chain(&simple.words).chain(targets);
        words.any(|word| test(word.text()))
    })
}

pub(crate) fn sets_options(lists: &[List]) -> bool {
    commands(lists)
        .into_iter()
        .any(|(_, command)| match command {
            Command::Simple(simple) => {
                simple
                    .assigns
                    .iter()
                    .any(|assign| assign.name.text().starts_with("options"))
                    || known_command(simple).is_some_and(|(command, _)| {
                        matches!(
                            command,
                            Known::Setopt | Known::Unsetopt | Known::Emulate | Known::Set
                        )
                    })
            }
            _ => false,
        })
}

pub(crate) fn reads_status(list: &List) -> bool {
    let bare = sole_simple(list).is_some_and(|simple| {
        let ends = simple
            .control
            .as_ref()
            .is_some_and(|control| matches!(control.flow, Flow::Return | Flow::Exit));
        ends && simple.redirects.is_empty() && command_words(simple).len() == 1
    });
    let text = top_level_text(std::slice::from_ref(list));
    bare || ["$?", "${?", "$status", "${status", "pipestatus"]
        .iter()
        .any(|read| text.contains(read))
}

pub(crate) fn top_level_text(lists: &[List]) -> String {
    let mut out = String::new();
    words_outside_functions(lists, &mut |word| {
        out.push_str(word.text());
        out.push('\n');
    });
    out
}

pub(crate) fn for_words(list: &ForList) -> Option<&[Word]> {
    match list {
        ForList::Words(words) => Some(words),
        _ => None,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/syntax/walk_tests.rs"]
mod tests;
