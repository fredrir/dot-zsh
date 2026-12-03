//! Parsed source text, and the line ranges each statement owns.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};

use super::shucked;
use super::tree::{Command, List, Program, Simple, Value, Word, same_simple};
use crate::diag::ParseError;

pub(crate) struct Script {
    pub text: String,
    line_starts: Vec<usize>,
    pub program: Program,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Segment {
    pub lists: Range<usize>,
    pub lines: RangeInclusive<usize>,
}

impl Script {
    pub(crate) fn parse(text: String) -> Result<Self, ParseError> {
        let program = parse(&text)?;
        let mut line_starts = vec![0];
        line_starts.extend(
            text.bytes()
                .enumerate()
                .filter(|(_, byte)| *byte == b'\n')
                .map(|(index, _)| index + 1),
        );
        if line_starts.last() == Some(&text.len()) && !text.is_empty() {
            line_starts.pop();
        }
        Ok(Self {
            text,
            line_starts,
            program,
        })
    }

    pub(crate) fn byte_range(&self, lines: &RangeInclusive<usize>) -> Range<usize> {
        let start = self.line_starts[lines.start() - 1];
        let end = self
            .line_starts
            .get(*lines.end())
            .copied()
            .unwrap_or(self.text.len());
        start..end
    }

    pub(crate) fn lines(&self, lines: &RangeInclusive<usize>) -> &str {
        &self.text[self.byte_range(lines)]
    }

    fn line(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|start| *start <= offset)
    }

    fn end_line(&self, list: &List) -> usize {
        self.line(list.span.end.saturating_sub(1).max(list.span.start))
    }

    pub(crate) fn segments(&self, lists: &[List]) -> Vec<Option<Segment>> {
        let mut segments = Vec::new();
        let mut index = 0;
        while index < lists.len() {
            let start = index;
            let mut end = self.end_line(&lists[index]);
            index += 1;
            while index < lists.len() && self.line(lists[index].span.start) <= end {
                end = end.max(self.end_line(&lists[index]));
                index += 1;
            }
            let last = lists
                .get(index)
                .map_or(end, |next| self.line(next.span.start) - 1);
            let lines = self.line(lists[start].span.start)..=last;
            match self.owns(&lists[start..index], &lines) {
                true => segments.push(Some(Segment {
                    lists: start..index,
                    lines,
                })),
                false => segments.extend((start..index).map(|_| None)),
            }
        }
        segments
    }

    fn owns(&self, lists: &[List], lines: &RangeInclusive<usize>) -> bool {
        let range = self.byte_range(lines);
        let spans = lists.iter().map(|list| list.span.clone());
        uncovered(range, spans).all(|gap| self.text.get(gap).is_some_and(blank))
    }
}

thread_local! {
    static PARSED: RefCell<HashMap<String, Result<Program, ParseError>>> =
        RefCell::new(HashMap::new());
    static WORDS: RefCell<HashMap<String, Word>> = RefCell::new(HashMap::new());
}

pub(crate) fn word(text: &str) -> Word {
    if let Some(word) = WORDS.with_borrow(|words| words.get(text).cloned()) {
        return word;
    }
    let word = shucked::word(text);
    WORDS.with_borrow_mut(|words| words.insert(text.to_string(), word.clone()));
    word
}

pub(crate) fn parse(text: &str) -> Result<Program, ParseError> {
    if let Some(parsed) = PARSED.with_borrow(|parsed| parsed.get(text).cloned()) {
        return parsed;
    }
    let parsed = parse_complete(text);
    PARSED.with_borrow_mut(|memo| memo.insert(text.to_string(), parsed.clone()));
    parsed
}

fn parse_complete(text: &str) -> Result<Program, ParseError> {
    let program = shucked::parse(text)?;
    let spans = program.lists.iter().map(|list| list.span.clone());
    let complete = uncovered(0..text.len(), spans).all(|gap| text.get(gap).is_some_and(blank));
    match complete {
        true => Ok(program),
        false => Err(ParseError::Incomplete),
    }
}

fn uncovered(
    range: Range<usize>,
    spans: impl Iterator<Item = Range<usize>>,
) -> impl Iterator<Item = Range<usize>> {
    let mut position = range.start;
    let mut gaps: Vec<Range<usize>> = Vec::new();
    for span in spans {
        gaps.push(position..span.start.clamp(position, range.end));
        position = position.max(span.end);
    }
    gaps.push(position.min(range.end)..range.end);
    gaps.into_iter()
}

fn blank(text: &str) -> bool {
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\n']);
        if let Some(after) = rest.strip_prefix("\\\n") {
            rest = after;
            continue;
        }
        match rest.strip_prefix('#') {
            Some(comment) => rest = comment.find('\n').map_or("", |at| &comment[at..]),
            None => return rest.is_empty(),
        }
    }
}

pub(crate) fn reprint(simple: &Simple) -> Option<String> {
    if !simple.redirects.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for assign in &simple.assigns {
        let operator = if assign.append { "+=" } else { "=" };
        let value = match &assign.value {
            Value::Scalar(value) => value.text().to_string(),
            Value::Array(values) => format!(
                "({})",
                values.iter().map(Word::text).collect::<Vec<_>>().join(" ")
            ),
        };
        parts.push(format!("{}{operator}{value}", assign.name.text()));
    }
    parts.extend(simple.words.iter().map(|word| word.text().to_string()));
    let text = parts.join(" ");
    let program = parse(&text).ok()?;
    let [list] = program.lists.as_slice() else {
        return None;
    };
    match &list.sublist.pipe.command {
        Command::Simple(reparsed) if same_simple(simple, reparsed) => Some(text),
        _ => None,
    }
}

pub(crate) fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
#[path = "../../tests/unit/syntax/script_tests.rs"]
mod tests;
