//! zshrs-parse: parsing, its workarounds, and lowering its tree into `tree`.

use std::borrow::Cow;
use std::cell::Cell;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Once;

use serde_json::Value as Json;
use zshrs_parse::lexer::untokenize_preserve_quotes;
use zshrs_parse::parser::{
    CaseArm, CaseTerm, ForList as ZshForList, HereDocInfo, ListFlags, RedirType, SublistFlags,
    SublistOp, ZshAssign, ZshAssignValue, ZshCase, ZshCommand, ZshCond, ZshFor, ZshFuncDef, ZshIf,
    ZshList, ZshParser, ZshPipe, ZshProgram, ZshRedir, ZshRepeat, ZshSimple, ZshSublist, ZshTry,
    ZshWhile,
};

use super::scan::scan;
use super::tree::{
    Arm, ArmEnd, Assign, Case, Command, Cond, For, ForList, Function, Heredoc, If, List, Logic,
    Pipe, Program, Redirect, RedirectKind, Repeat, Simple, Sublist, Try, Value, While, Word,
};
use crate::diag::ParseError;

// FNV-1a of zshrs-parse's canonical JSON: the values change with the parser
pub(crate) type Fingerprint = u64;

const ANONYMOUS: &str = "_zshrs_anon_";

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn parse(text: &str) -> Result<(Program, Reading), ParseError> {
    parse_either(text).map(|(program, reading)| (lower(program), reading))
}

pub(super) fn parse_as(text: &str, reading: Reading) -> Result<Program, ParseError> {
    parse_raw_as(text, reading).map(lower)
}

pub(super) fn fingerprint<'a>(
    texts: impl IntoIterator<Item = &'a str>,
    reading: Reading,
) -> Option<Fingerprint> {
    let mut lists = Vec::new();
    for text in texts {
        lists.extend(parse_raw_as(text, reading).ok()?.lists);
    }
    Some(canonical_hash(&lists))
}

pub(super) fn body_fingerprint(body: &Program) -> Fingerprint {
    canonical_hash(&raise(body))
}

pub(super) fn same_spelling(left: &str, right: &str) -> bool {
    let anonymous = |spelling: &str| spelling.starts_with(ANONYMOUS);
    match (anonymous(left), anonymous(right)) {
        (false, false) => left == right,
        (left, right) => left && right,
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Reading {
    pub joined: bool,
    else_blocks: bool,
}

const READINGS: [Reading; 3] = [
    Reading {
        joined: true,
        else_blocks: false,
    },
    Reading {
        joined: false,
        else_blocks: true,
    },
    Reading {
        joined: true,
        else_blocks: true,
    },
];

const ELSE_MARK: &str = "__dz_else";

fn parse_either(text: &str) -> Result<(ZshProgram, Reading), ParseError> {
    let error = match parse_complete(text) {
        Ok(program) => return Ok((program, Reading::default())),
        Err(error) => error,
    };
    READINGS
        .into_iter()
        .find_map(|reading| {
            parse_raw_as(text, reading)
                .ok()
                .map(|program| (program, reading))
        })
        .ok_or(error)
}

fn parse_raw_as(text: &str, reading: Reading) -> Result<ZshProgram, ParseError> {
    let text = if reading.joined {
        join_array_lines(text)
    } else {
        Cow::Borrowed(text)
    };
    match parse_complete(&text) {
        Err(error) if reading.else_blocks => parse_else_blocks(&text).ok_or(error),
        parsed => parsed,
    }
}

const MAX_UNSURE: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ElseAfter {
    Separator,
    Brace,
}

fn parse_else_blocks(text: &str) -> Option<ZshProgram> {
    let bytes = text.as_bytes();
    let reserved: Vec<(&str, usize)> = scan(text)
        .words
        .into_iter()
        .map(|word| (&text[word.range.clone()], word.range))
        .filter(|(word, range)| {
            matches!(*word, "if" | "then" | "elif" | "else" | "fi")
                && command_position(bytes, range.start)
        })
        .map(|(word, range)| (word, range.end))
        .collect();
    let mut sure = Vec::new();
    let mut unsure = Vec::new();
    let mut guess = Vec::new();
    for (index, &(word, end)) in reserved.iter().enumerate() {
        if word != "else" || !opens_block(bytes, end) {
            continue;
        }
        match else_after(bytes, end - word.len()) {
            Some(ElseAfter::Separator) => sure.push(end),
            Some(ElseAfter::Brace) => {
                unsure.push(end);
                guess.push(takes_then(&reserved[..index]));
            }
            None => {}
        }
    }
    let rest = mark_choices(unsure.len())
        .into_iter()
        .filter(|chosen| *chosen != guess);
    std::iter::once(guess.clone())
        .chain(rest)
        .find_map(|chosen| {
            let mut ends: Vec<usize> = unsure
                .iter()
                .zip(chosen)
                .filter_map(|(end, chosen)| chosen.then_some(*end))
                .chain(sure.iter().copied())
                .collect();
            ends.sort_unstable();
            parse_marked(text, &ends)
        })
}

fn parse_marked(text: &str, ends: &[usize]) -> Option<ZshProgram> {
    if ends.is_empty() {
        return None;
    }
    let mark = format!(" {ELSE_MARK};");
    let mut marked = String::with_capacity(text.len() + ends.len() * mark.len());
    let mut position = 0;
    for &end in ends {
        marked.push_str(&text[position..end]);
        marked.push_str(&mark);
        position = end;
    }
    marked.push_str(&text[position..]);
    let program = parse_complete(&marked).ok()?;
    unmark(program, &mark, ends.len())
}

fn else_after(bytes: &[u8], start: usize) -> Option<ElseAfter> {
    match bytes[..start]
        .iter()
        .rev()
        .find(|byte| !matches!(byte, b' ' | b'\t'))
    {
        None | Some(b'\n' | b';') => Some(ElseAfter::Separator),
        Some(b'}') => Some(ElseAfter::Brace),
        Some(_) => None,
    }
}

fn command_position(bytes: &[u8], start: usize) -> bool {
    let before = bytes[..start]
        .iter()
        .rposition(|byte| !matches!(byte, b' ' | b'\t'));
    let Some(last) = before else {
        return true;
    };
    if matches!(
        bytes[last],
        b'\n' | b';' | b'&' | b'|' | b'!' | b'{' | b'}' | b'(' | b')'
    ) {
        return true;
    }
    let word_start = bytes[..=last]
        .iter()
        .rposition(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
        .map_or(0, |at| at + 1);
    matches!(
        &bytes[word_start..=last],
        b"if" | b"then" | b"elif" | b"else" | b"do" | b"while" | b"until"
    )
}

fn takes_then(reserved: &[(&str, usize)]) -> bool {
    let mut depth = 0usize;
    for &(word, _) in reserved.iter().rev() {
        match word {
            "fi" => depth += 1,
            "if" if depth == 0 => return false,
            "if" => depth -= 1,
            "then" if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn mark_choices(count: usize) -> Vec<Vec<bool>> {
    if count > MAX_UNSURE {
        return vec![vec![false; count], vec![true; count]];
    }
    let mut masks: Vec<u32> = (0..1u32 << count).collect();
    masks.sort_by_key(|mask| mask.count_ones());
    masks
        .into_iter()
        .map(|mask| (0..count).map(|index| mask & (1 << index) != 0).collect())
        .collect()
}

fn opens_block(bytes: &[u8], end: usize) -> bool {
    let mut position = end;
    while let Some(byte) = bytes.get(position) {
        match byte {
            b' ' | b'\t' | b'\n' | b';' => position += 1,
            b'#' => {
                while bytes.get(position).is_some_and(|byte| *byte != b'\n') {
                    position += 1;
                }
            }
            b'{' => {
                return bytes
                    .get(position + 1)
                    .is_none_or(|next| matches!(next, b' ' | b'\t' | b'\n'));
            }
            _ => return false,
        }
    }
    false
}

fn unmark(program: ZshProgram, mark: &str, marks: usize) -> Option<ZshProgram> {
    fn walk(value: &mut Json, mark: &str, removed: &mut usize) {
        match value {
            Json::Object(map) => {
                if let Some(Json::Array(lists)) = map.get_mut("lists")
                    && lists.first().is_some_and(|first| {
                        serde_json::from_value::<ZshList>(first.clone())
                            .is_ok_and(|list| sole_word(&list, ELSE_MARK))
                    })
                {
                    lists.remove(0);
                    *removed += 1;
                }
                if let Some(Json::String(source)) = map.get_mut("body_source") {
                    *source = source.replace(mark, "");
                }
                map.values_mut()
                    .for_each(|value| walk(value, mark, removed));
            }
            Json::Array(items) => items
                .iter_mut()
                .for_each(|value| walk(value, mark, removed)),
            _ => {}
        }
    }
    let mut value = serde_json::to_value(program).ok()?;
    let mut removed = 0;
    walk(&mut value, mark, &mut removed);
    if removed != marks {
        return None;
    }
    serde_json::from_value(value).ok()
}

fn join_array_lines(text: &str) -> Cow<'_, str> {
    let newlines = scan(text).array_newlines;
    if newlines.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut joined = String::with_capacity(text.len() + 2 * newlines.len());
    let mut position = 0;
    for newline in newlines {
        joined.push_str(&text[position..newline]);
        joined.push_str(" \\");
        position = newline;
    }
    joined.push_str(&text[position..]);
    Cow::Owned(joined)
}

fn parse_complete(text: &str) -> Result<ZshProgram, ParseError> {
    let mut program = parse_raw(&format!("{text}\n:\n"))?;
    let sentinel = program
        .lists
        .pop()
        .is_some_and(|last| sole_word(&last, ":"));
    if sentinel {
        Ok(program)
    } else {
        Err(ParseError::Incomplete)
    }
}

fn sole_word(list: &ZshList, word: &str) -> bool {
    !list.flags.async_
        && list.sublist.next.is_none()
        && list.sublist.pipe.next.is_none()
        && matches!(&list.sublist.pipe.cmd, ZshCommand::Simple(simple)
            if simple.assigns.is_empty() && simple.redirs.is_empty()
                && simple.words.len() == 1 && untokenize_preserve_quotes(&simple.words[0]) == word)
}

fn parse_raw(text: &str) -> Result<ZshProgram, ParseError> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !QUIET.with(Cell::get) {
                previous(info);
            }
        }));
    });
    QUIET.with(|quiet| quiet.set(true));
    let result = panic::catch_unwind(AssertUnwindSafe(|| ZshParser::new(text).parse()));
    QUIET.with(|quiet| quiet.set(false));
    match result {
        Ok(Ok(program)) => Ok(program),
        Ok(Err(errors)) => Err(errors.first().map_or(ParseError::Unspecified, |error| {
            ParseError::Syntax(error.to_string())
        })),
        Err(_) => Err(ParseError::ParserPanic),
    }
}

pub(super) fn respace(text: &str) -> Option<String> {
    let opens = scan(text).subshell_parens;
    if opens.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len() + opens.len());
    let mut position = 0;
    for open in opens {
        out.push_str(&text[position..=open]);
        out.push(' ');
        position = open + 1;
    }
    out.push_str(&text[position..]);
    Some(out)
}

fn canonical_hash<T: serde::Serialize + ?Sized>(node: &T) -> Fingerprint {
    let mut value = serde_json::to_value(node).unwrap_or_default();
    strip_positions(&mut value);
    let mut canonical = String::new();
    write_canonical(&value, &mut canonical);
    super::script::hash(&canonical)
}

fn write_canonical(value: &Json, out: &mut String) {
    match value {
        Json::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Json::String(key.clone()).to_string());
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
        Json::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

fn strip_positions(value: &mut Json) {
    match value {
        Json::Object(map) => {
            map.remove("lineno");
            map.remove("body_source");
            map.values_mut().for_each(strip_positions);
        }
        Json::Array(items) => items.iter_mut().for_each(strip_positions),
        Json::String(string) if string.starts_with(ANONYMOUS) => {
            *string = ANONYMOUS.to_string();
        }
        _ => {}
    }
}

fn lower(program: ZshProgram) -> Program {
    Program {
        lists: program.lists.into_iter().map(list).collect(),
    }
}

fn list(list: ZshList) -> List {
    List {
        sublist: sublist(list.sublist),
        background: list.flags.async_,
        disown: list.flags.disown,
    }
}

fn sublist(sublist: ZshSublist) -> Sublist {
    Sublist {
        pipe: pipe(sublist.pipe),
        next: sublist.next.map(|(operator, next)| {
            let logic = match operator {
                SublistOp::And => Logic::And,
                SublistOp::Or => Logic::Or,
            };
            (logic, Box::new(self::sublist(*next)))
        }),
        negated: sublist.flags.not,
        coproc: sublist.flags.coproc,
    }
}

fn pipe(pipe: ZshPipe) -> Pipe {
    Pipe {
        command: command(pipe.cmd),
        next: pipe.next.map(|next| Box::new(self::pipe(*next))),
        line: usize::try_from(pipe.lineno).unwrap_or(usize::MAX),
        stderr: pipe.merge_stderr,
    }
}

fn command(command: ZshCommand) -> Command {
    match command {
        ZshCommand::Simple(node) => Command::Simple(simple(node)),
        ZshCommand::Subsh(body) => Command::Subshell(lower(*body)),
        ZshCommand::Cursh(body) => Command::Group(lower(*body)),
        ZshCommand::For(node) => Command::For(For {
            var: word(node.var),
            list: match node.list {
                ZshForList::Words(items) => ForList::Words(words(items)),
                ZshForList::CStyle { init, cond, step } => ForList::Arithmetic {
                    init: word(init),
                    cond: word(cond),
                    step: word(step),
                },
                ZshForList::Positional => ForList::Positional,
            },
            body: lower(*node.body),
            select: node.is_select,
        }),
        ZshCommand::Case(node) => Command::Case(Case {
            word: word(node.word),
            arms: node
                .arms
                .into_iter()
                .map(|arm| Arm {
                    patterns: words(arm.patterns),
                    body: lower(arm.body),
                    end: match arm.terminator {
                        CaseTerm::Break => ArmEnd::Break,
                        CaseTerm::Continue => ArmEnd::FallThrough,
                        CaseTerm::TestNext => ArmEnd::TestNext,
                    },
                })
                .collect(),
        }),
        ZshCommand::If(node) => Command::If(If {
            cond: lower(*node.cond),
            then: lower(*node.then),
            elif: node
                .elif
                .into_iter()
                .map(|(cond, body)| (lower(cond), lower(body)))
                .collect(),
            else_: node.else_.map(|body| lower(*body)),
        }),
        ZshCommand::While(node) | ZshCommand::Until(node) => Command::While(While {
            cond: lower(*node.cond),
            body: lower(*node.body),
            until: node.until,
        }),
        ZshCommand::Repeat(node) => Command::Repeat(Repeat {
            count: word(node.count),
            body: lower(*node.body),
        }),
        ZshCommand::FuncDef(node) => Command::Function(function(node)),
        ZshCommand::Time(timed) => Command::Time(timed.map(|timed| Box::new(sublist(*timed)))),
        ZshCommand::Cond(node) => Command::Cond(cond(node)),
        ZshCommand::Arith(expr) => Command::Arith(word(expr)),
        ZshCommand::Try(node) => Command::Try(Try {
            body: lower(*node.try_block),
            always: lower(*node.always),
        }),
        ZshCommand::Redirected(inner, redirects) => Command::Redirected(
            Box::new(self::command(*inner)),
            redirects.into_iter().map(redirect).collect(),
        ),
    }
}

fn simple(node: ZshSimple) -> Simple {
    Simple {
        assigns: node
            .assigns
            .into_iter()
            .map(|assign| Assign {
                name: word(assign.name),
                value: match assign.value {
                    ZshAssignValue::Scalar(value) => Value::Scalar(word(value)),
                    ZshAssignValue::Array(values) => Value::Array(words(values)),
                },
                append: assign.append,
            })
            .collect(),
        words: words(node.words),
        redirects: node.redirs.into_iter().map(redirect).collect(),
    }
}

fn redirect(node: ZshRedir) -> Redirect {
    Redirect {
        kind: match node.rtype {
            RedirType::Write => RedirectKind::Write,
            RedirType::Writenow => RedirectKind::Clobber,
            RedirType::Append => RedirectKind::Append,
            RedirType::Appendnow => RedirectKind::AppendClobber,
            RedirType::Read => RedirectKind::Read,
            RedirType::ReadWrite => RedirectKind::ReadWrite,
            RedirType::Heredoc => RedirectKind::Heredoc,
            RedirType::HeredocDash => RedirectKind::HeredocDash,
            RedirType::Herestr => RedirectKind::Herestring,
            RedirType::MergeIn => RedirectKind::DupIn,
            RedirType::MergeOut => RedirectKind::DupOut,
            RedirType::ErrWrite => RedirectKind::ErrWrite,
            RedirType::ErrWritenow => RedirectKind::ErrClobber,
            RedirType::ErrAppend => RedirectKind::ErrAppend,
            RedirType::ErrAppendnow => RedirectKind::ErrAppendClobber,
            RedirType::InPipe => RedirectKind::InPipe,
            RedirType::OutPipe => RedirectKind::OutPipe,
        },
        fd: node.fd,
        target: word(node.name),
        heredoc: node.heredoc.map(|heredoc| Heredoc {
            body: word(heredoc.content),
            terminator: word(heredoc.terminator),
            quoted: heredoc.quoted,
        }),
        variable: node.varid.map(word),
    }
}

fn function(node: ZshFuncDef) -> Function {
    let anonymous = node.auto_call_args.is_some();
    Function {
        names: if anonymous {
            Vec::new()
        } else {
            words(node.names)
        },
        arguments: node.auto_call_args.map(words),
        body: lower(*node.body),
        tracing: node.tracing,
        source: node.body_source.map(word),
    }
}

fn cond(node: ZshCond) -> Cond {
    match node {
        ZshCond::Not(inner) => Cond::Not(Box::new(cond(*inner))),
        ZshCond::And(left, right) => Cond::And(Box::new(cond(*left)), Box::new(cond(*right))),
        ZshCond::Or(left, right) => Cond::Or(Box::new(cond(*left)), Box::new(cond(*right))),
        ZshCond::Unary(operator, operand) => Cond::Unary(word(operator), word(operand)),
        ZshCond::Binary(left, operator, right) => {
            Cond::Binary(word(left), word(operator), word(right))
        }
        ZshCond::Regex(left, right) => Cond::Regex(word(left), word(right)),
    }
}

fn words(spellings: Vec<String>) -> Vec<Word> {
    spellings.into_iter().map(word).collect()
}

fn word(spelling: String) -> Word {
    Word::new(untokenize_preserve_quotes(&spelling), spelling)
}

fn raise(program: &Program) -> ZshProgram {
    ZshProgram {
        lists: program.lists.iter().map(raise_list).collect(),
    }
}

fn raise_list(list: &List) -> ZshList {
    ZshList {
        sublist: raise_sublist(&list.sublist),
        flags: ListFlags {
            async_: list.background,
            disown: list.disown,
        },
    }
}

fn raise_sublist(sublist: &Sublist) -> ZshSublist {
    ZshSublist {
        pipe: raise_pipe(&sublist.pipe),
        next: sublist.next.as_ref().map(|(logic, next)| {
            let operator = match logic {
                Logic::And => SublistOp::And,
                Logic::Or => SublistOp::Or,
            };
            (operator, Box::new(raise_sublist(next)))
        }),
        flags: SublistFlags {
            coproc: sublist.coproc,
            not: sublist.negated,
        },
    }
}

fn raise_pipe(pipe: &Pipe) -> ZshPipe {
    ZshPipe {
        cmd: raise_command(&pipe.command),
        next: pipe.next.as_ref().map(|next| Box::new(raise_pipe(next))),
        lineno: u64::try_from(pipe.line).unwrap_or(u64::MAX),
        merge_stderr: pipe.stderr,
    }
}

fn raise_command(command: &Command) -> ZshCommand {
    let body = |program: &Program| Box::new(raise(program));
    match command {
        Command::Simple(node) => ZshCommand::Simple(raise_simple(node)),
        Command::Subshell(program) => ZshCommand::Subsh(body(program)),
        Command::Group(program) => ZshCommand::Cursh(body(program)),
        Command::For(node) => ZshCommand::For(ZshFor {
            var: spelled(&node.var),
            list: match &node.list {
                ForList::Words(items) => ZshForList::Words(spelled_all(items)),
                ForList::Arithmetic { init, cond, step } => ZshForList::CStyle {
                    init: spelled(init),
                    cond: spelled(cond),
                    step: spelled(step),
                },
                ForList::Positional => ZshForList::Positional,
            },
            body: body(&node.body),
            is_select: node.select,
        }),
        Command::Case(node) => ZshCommand::Case(ZshCase {
            word: spelled(&node.word),
            arms: node
                .arms
                .iter()
                .map(|arm| CaseArm {
                    patterns: spelled_all(&arm.patterns),
                    body: raise(&arm.body),
                    terminator: match arm.end {
                        ArmEnd::Break => CaseTerm::Break,
                        ArmEnd::FallThrough => CaseTerm::Continue,
                        ArmEnd::TestNext => CaseTerm::TestNext,
                    },
                })
                .collect(),
        }),
        Command::If(node) => ZshCommand::If(ZshIf {
            cond: body(&node.cond),
            then: body(&node.then),
            elif: node
                .elif
                .iter()
                .map(|(cond, then)| (raise(cond), raise(then)))
                .collect(),
            else_: node.else_.as_ref().map(body),
        }),
        Command::While(node) => ZshCommand::While(ZshWhile {
            cond: body(&node.cond),
            body: body(&node.body),
            until: node.until,
        }),
        Command::Repeat(node) => ZshCommand::Repeat(ZshRepeat {
            count: spelled(&node.count),
            body: body(&node.body),
        }),
        Command::Function(node) => ZshCommand::FuncDef(ZshFuncDef {
            names: match node.is_anonymous() {
                true => vec![ANONYMOUS.to_string()],
                false => spelled_all(&node.names),
            },
            body: body(&node.body),
            tracing: node.tracing,
            auto_call_args: node.arguments.as_deref().map(spelled_all),
            body_source: node.source.as_ref().map(spelled),
        }),
        Command::Time(timed) => {
            ZshCommand::Time(timed.as_ref().map(|timed| Box::new(raise_sublist(timed))))
        }
        Command::Cond(node) => ZshCommand::Cond(raise_cond(node)),
        Command::Arith(expr) => ZshCommand::Arith(spelled(expr)),
        Command::Try(node) => ZshCommand::Try(ZshTry {
            try_block: body(&node.body),
            always: body(&node.always),
        }),
        Command::Redirected(inner, redirects) => ZshCommand::Redirected(
            Box::new(raise_command(inner)),
            redirects.iter().map(raise_redirect).collect(),
        ),
    }
}

fn raise_simple(node: &Simple) -> ZshSimple {
    ZshSimple {
        assigns: node
            .assigns
            .iter()
            .map(|assign| ZshAssign {
                name: spelled(&assign.name),
                value: match &assign.value {
                    Value::Scalar(value) => ZshAssignValue::Scalar(spelled(value)),
                    Value::Array(values) => ZshAssignValue::Array(spelled_all(values)),
                },
                append: assign.append,
            })
            .collect(),
        words: spelled_all(&node.words),
        redirs: node.redirects.iter().map(raise_redirect).collect(),
    }
}

fn raise_redirect(node: &Redirect) -> ZshRedir {
    ZshRedir {
        rtype: match node.kind {
            RedirectKind::Write => RedirType::Write,
            RedirectKind::Clobber => RedirType::Writenow,
            RedirectKind::Append => RedirType::Append,
            RedirectKind::AppendClobber => RedirType::Appendnow,
            RedirectKind::Read => RedirType::Read,
            RedirectKind::ReadWrite => RedirType::ReadWrite,
            RedirectKind::Heredoc => RedirType::Heredoc,
            RedirectKind::HeredocDash => RedirType::HeredocDash,
            RedirectKind::Herestring => RedirType::Herestr,
            RedirectKind::DupIn => RedirType::MergeIn,
            RedirectKind::DupOut => RedirType::MergeOut,
            RedirectKind::ErrWrite => RedirType::ErrWrite,
            RedirectKind::ErrClobber => RedirType::ErrWritenow,
            RedirectKind::ErrAppend => RedirType::ErrAppend,
            RedirectKind::ErrAppendClobber => RedirType::ErrAppendnow,
            RedirectKind::InPipe => RedirType::InPipe,
            RedirectKind::OutPipe => RedirType::OutPipe,
        },
        fd: node.fd,
        name: spelled(&node.target),
        heredoc: node.heredoc.as_ref().map(|heredoc| HereDocInfo {
            content: spelled(&heredoc.body),
            terminator: spelled(&heredoc.terminator),
            quoted: heredoc.quoted,
        }),
        varid: node.variable.as_ref().map(spelled),
        heredoc_idx: None,
    }
}

fn raise_cond(node: &Cond) -> ZshCond {
    match node {
        Cond::Not(inner) => ZshCond::Not(Box::new(raise_cond(inner))),
        Cond::And(left, right) => {
            ZshCond::And(Box::new(raise_cond(left)), Box::new(raise_cond(right)))
        }
        Cond::Or(left, right) => {
            ZshCond::Or(Box::new(raise_cond(left)), Box::new(raise_cond(right)))
        }
        Cond::Unary(operator, operand) => ZshCond::Unary(spelled(operator), spelled(operand)),
        Cond::Binary(left, operator, right) => {
            ZshCond::Binary(spelled(left), spelled(operator), spelled(right))
        }
        Cond::Regex(left, right) => ZshCond::Regex(spelled(left), spelled(right)),
    }
}

fn spelled_all(words: &[Word]) -> Vec<String> {
    words.iter().map(spelled).collect()
}

fn spelled(word: &Word) -> String {
    word.spelling().to_string()
}

#[cfg(test)]
#[path = "../../tests/unit/syntax/zshrs_tests.rs"]
mod tests;
