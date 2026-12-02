//! Questions about parsed statements that do not depend on build state.

use super::known::Known;
use super::tree::{Bodies, Command, ForList, List, Pipe, Simple, each_word, simple_words};

pub(crate) fn words(simple: &Simple) -> Vec<String> {
    simple
        .words
        .iter()
        .map(|word| word.text().to_string())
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
    let mut out = Vec::new();
    let mut sublist = Some(&list.sublist);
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

pub(crate) fn visit<'a>(lists: &'a [List], depth: usize, out: &mut Vec<(usize, Visit<'a>)>) {
    for list in lists {
        for pipe in pipes(list) {
            command(&pipe.command, depth, out);
        }
    }
}

pub(crate) enum Visit<'a> {
    Command(&'a Command),
    Subshell,
}

fn command<'a>(cmd: &'a Command, depth: usize, out: &mut Vec<(usize, Visit<'a>)>) {
    out.push((depth, Visit::Command(cmd)));
    match cmd {
        Command::Subshell(_) => out.push((depth, Visit::Subshell)),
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
        _ => {}
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Return {
    pub depth: Option<usize>,
    pub argument: Option<String>,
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
            let words = words(simple);
            if words.first().and_then(|word| Known::parse(word)) == Some(Known::Return) {
                if words.len() > 2 || !simple.redirects.is_empty() {
                    return None;
                }
                out.push(Return {
                    depth,
                    argument: words.get(1).cloned(),
                });
            }
        }
        Command::Subshell(body) if depth.is_some() && contains_word(&body.lists, "return") => {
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
        Command::Time(Some(_)) if depth.is_some() => return None,
        _ => {}
    }
    Some(())
}

pub(crate) fn contains_word(lists: &[List], name: &str) -> bool {
    let quoted = format!("\"{name}");
    let mut found = false;
    each_word(lists, Bodies::Enter, &mut |word| {
        let spelling = word.spelling();
        found |= spelling == name || spelling.ends_with(&quoted);
    });
    found
}

pub(crate) fn mentions(simple: &Simple, needle: &str) -> bool {
    let mut found = false;
    simple_words(simple, &mut |word| {
        found |= word.spelling().contains(needle);
    });
    found
}

pub(crate) fn function_names(lists: &[List]) -> Vec<String> {
    let mut visits = Vec::new();
    visit(lists, 0, &mut visits);
    visits
        .iter()
        .filter_map(|(_, visit)| match visit {
            Visit::Command(Command::Function(node)) if !node.is_anonymous() => Some(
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
    let mut visits = Vec::new();
    visit(lists, 0, &mut visits);
    visits
        .iter()
        .any(|(_, visit)| matches!(visit, Visit::Command(Command::Function(_))))
}

pub(crate) fn contains_loop_control(lists: &[List]) -> bool {
    ["break", "continue", "return"]
        .iter()
        .any(|word| contains_word(lists, word))
}

pub(crate) fn assigned(lists: &[List]) -> Vec<String> {
    let mut visits = Vec::new();
    visit(lists, 0, &mut visits);
    let mut names = Vec::new();
    for (_, visit) in visits {
        let Visit::Command(cmd) = visit else { continue };
        match cmd {
            Command::Simple(simple) => {
                names.extend(
                    simple
                        .assigns
                        .iter()
                        .map(|assign| assign.state_name().to_string()),
                );
                let words = words(simple);
                let command = words.first().and_then(|word| Known::parse(word));
                if command.is_some_and(|command| {
                    command.declares() || matches!(command, Known::Read | Known::Unset)
                }) {
                    names.extend(
                        words[1..]
                            .iter()
                            .filter(|word| !word.starts_with(['-', '+']))
                            .map(|word| word.split('=').next().unwrap_or_default().to_string()),
                    );
                }
            }
            Command::For(node) => names.push(node.state_name().to_string()),
            _ => {}
        }
    }
    names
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

fn command_words(simple: &Simple) -> Vec<String> {
    let words: Vec<String> = words(simple)
        .iter()
        .map(|word| word.trim_matches(['\'', '"']).to_string())
        .collect();
    match words.split_first() {
        Some((first, rest)) if Known::parse(first) == Some(Known::Builtin) => rest.to_vec(),
        _ => words,
    }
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

pub(crate) fn changes_emulation_in(lists: &[List], in_function: bool) -> bool {
    let mut visits = Vec::new();
    visit(lists, 0, &mut visits);
    visits.iter().any(|(_, visit)| match visit {
        Visit::Command(Command::Simple(simple)) => sets_emulation(simple, in_function),
        Visit::Command(Command::Function(node)) => changes_emulation_in(&node.body.lists, true),
        _ => false,
    })
}

pub(crate) fn sets_local_options(lists: &[List]) -> bool {
    let mut visits = Vec::new();
    visit(lists, 0, &mut visits);
    visits.iter().any(|(_, visit)| match visit {
        Visit::Command(Command::Simple(simple)) => match known_command(simple) {
            Some((Known::Emulate, args)) => args
                .iter()
                .any(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains('L')),
            Some((Known::Setopt, args)) => args.iter().any(|arg| local_option(arg)),
            _ => false,
        },
        _ => false,
    })
}

const LOCAL_OPTIONS: &[&str] = &["localoptions", "localpatterns", "localtraps"];

pub(crate) fn option_name(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| *c != '_')
        .flat_map(char::to_lowercase)
        .collect();
    name.strip_prefix("no").map_or(name.clone(), str::to_string)
}

pub(crate) fn local_option(arg: &str) -> bool {
    LOCAL_OPTIONS.contains(&option_name(arg).as_str())
}

pub(crate) fn sets_options(lists: &[List]) -> bool {
    let mut visits = Vec::new();
    visit(lists, 0, &mut visits);
    visits.iter().any(|(_, visit)| match visit {
        Visit::Command(Command::Simple(simple)) => {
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
        simple.redirects.is_empty()
            && matches!(known_command(simple), Some((Known::Return | Known::Exit, args)) if args.is_empty())
    });
    let text = top_level_text(std::slice::from_ref(list));
    bare || ["$?", "${?", "$status", "${status", "pipestatus"]
        .iter()
        .any(|read| text.contains(read))
}

pub(crate) fn top_level_text(lists: &[List]) -> String {
    let mut out = String::new();
    each_word(lists, Bodies::Skip, &mut |word| {
        out.push_str(word.text());
        out.push('\n');
    });
    out
}

pub(crate) fn for_words(list: &ForList) -> Option<Vec<String>> {
    match list {
        ForList::Words(words) => Some(words.iter().map(|word| word.text().to_string()).collect()),
        _ => None,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/syntax/walk_tests.rs"]
mod tests;
