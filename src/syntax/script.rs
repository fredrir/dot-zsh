//! Parsed source text, and the line ranges each statement owns.

use std::ops::RangeInclusive;

use super::tree::{Command, List, Program, Simple, Value, Word, same_exactly, same_lists};
use super::zshrs::{self, Fingerprint, Reading};
use crate::diag::ParseError;

pub(crate) struct Script {
    pub text: String,
    line_starts: Vec<usize>,
    pub program: Program,
    reading: Reading,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Segment {
    pub lists: std::ops::Range<usize>,
    pub lines: RangeInclusive<usize>,
}

impl Script {
    pub(crate) fn parse(text: String) -> Result<Self, ParseError> {
        let (program, reading) = zshrs::parse(&text)?;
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
            reading,
        })
    }

    pub(crate) fn parse_generated(
        text: &str,
        accept: impl FnOnce(&str) -> bool,
    ) -> Result<Self, ParseError> {
        let error = match Self::parse(text.to_string()) {
            Ok(script) => return Ok(script),
            Err(error) => error,
        };
        match zshrs::respace(text).and_then(|text| Self::parse(text).ok()) {
            Some(script) if accept(&script.text) => Ok(script),
            _ => Err(error),
        }
    }

    pub(crate) fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    pub(crate) fn byte_range(&self, lines: &RangeInclusive<usize>) -> std::ops::Range<usize> {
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

    pub(crate) fn segments(&self, lists: &[List], last: usize) -> Vec<Option<Segment>> {
        let starts: Vec<usize> = lists.iter().map(start_line).collect();
        let mut segments = Vec::new();
        let mut index = 0;
        while index < lists.len() {
            let first = next_group(&starts, index);
            let mut group = first;
            let mut found = None;
            for _ in 0..MAX_JOINED {
                let lines = if group < lists.len() {
                    Some(starts[index]..=starts[group].saturating_sub(1).max(starts[index]))
                        .filter(|lines| self.reproduces(lines, &lists[index..group]))
                } else {
                    (starts[index]..=last)
                        .map(|end| starts[index]..=end)
                        .find(|lines| self.reproduces(lines, &lists[index..group]))
                };
                if lines.is_some() || group >= lists.len() {
                    found = lines;
                    break;
                }
                group = next_group(&starts, group);
            }
            match found {
                Some(lines) => {
                    segments.push(Some(Segment {
                        lists: index..group,
                        lines,
                    }));
                    index = group;
                }
                None => {
                    segments.extend((index..first).map(|_| None));
                    index = first;
                }
            }
        }
        segments
    }

    fn reproduces(&self, lines: &RangeInclusive<usize>, lists: &[List]) -> bool {
        if *lines.end() > self.line_count() || lines.start() > lines.end() {
            return false;
        }
        zshrs::parse_as(self.lines(lines), self.reading)
            .is_ok_and(|program| same_lists(&program.lists, lists))
    }

    pub(crate) fn fingerprint(&self, segments: &[&Segment]) -> Option<Fingerprint> {
        let texts = segments.iter().map(|segment| self.lines(&segment.lines));
        zshrs::fingerprint(texts, self.reading)
    }
}

fn next_group(starts: &[usize], index: usize) -> usize {
    let mut next = index + 1;
    while next < starts.len() && starts[next] == starts[index] {
        next += 1;
    }
    next
}

pub(crate) fn start_line(list: &List) -> usize {
    list.sublist.pipe.line.max(1)
}

const MAX_JOINED: usize = 4;

pub(crate) fn parse(text: &str) -> Result<Program, ParseError> {
    zshrs::parse(text).map(|(program, _)| program)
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
        parts.push(format!("{}{operator}{value}", assign.state_name()));
    }
    parts.extend(simple.words.iter().map(|word| word.text().to_string()));
    let text = parts.join(" ");
    let program = parse(&text).ok()?;
    let [list] = program.lists.as_slice() else {
        return None;
    };
    match &list.sublist.pipe.command {
        Command::Simple(reparsed) if same_exactly(simple, reparsed) => Some(text),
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
