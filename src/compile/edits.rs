use std::ops::{Range, RangeInclusive};

use crate::alias;
use crate::script::Script;

#[derive(Default)]
pub struct Edits {
    lines: Vec<(RangeInclusive<usize>, String)>,
    bytes: Vec<(Range<usize>, String)>,
    pub aliases: Vec<alias::Edit>,
    pub alias_done: Vec<Range<usize>>,
    pub functions: Vec<Range<usize>>,
    pub zero_done: Vec<usize>,
    pub returns_rewritten: usize,
    pub returns_omitted: usize,
}

impl Edits {
    pub fn replace_lines(&mut self, lines: RangeInclusive<usize>, text: String) {
        self.lines.push((lines, text));
    }

    pub fn replace_bytes(&mut self, range: Range<usize>, text: String) {
        self.bytes.push((range, text));
    }

    pub fn len(&self) -> usize {
        self.lines.len() + self.bytes.len()
    }

    pub fn mark(&self) -> (usize, usize, usize) {
        (self.lines.len(), self.bytes.len(), self.alias_done.len())
    }

    pub fn replaced_since(&self, mark: (usize, usize, usize)) -> bool {
        self.lines.len() > mark.0 || self.bytes.len() > mark.1
    }

    pub fn handled_since(&self, script: &Script, mark: (usize, usize, usize)) -> Vec<Range<usize>> {
        let (lines, bytes, done) = mark;
        self.lines[lines..]
            .iter()
            .map(|(lines, _)| script.byte_range(lines))
            .chain(self.bytes[bytes..].iter().map(|(range, _)| range.clone()))
            .chain(self.alias_done[done..].iter().cloned())
            .collect()
    }

    pub fn in_function(&self, offset: usize) -> bool {
        self.functions.iter().any(|range| range.contains(&offset))
    }

    pub fn render(&self, script: &Script) -> String {
        self.render_with(script, 0..script.text.len(), |text| text)
    }

    pub fn render_within(&self, script: &Script, bounds: Range<usize>) -> String {
        self.render_with(script, bounds, |text| text)
    }

    pub fn skeleton(&self, script: &Script) -> String {
        self.render_with(script, 0..script.text.len(), |text| {
            if text.is_empty() { "" } else { ":\n" }
        })
    }

    fn render_with<'a>(
        &'a self,
        script: &Script,
        bounds: Range<usize>,
        line_text: impl Fn(&'a str) -> &'a str,
    ) -> String {
        let mut edits: Vec<(Range<usize>, &str, bool)> = self
            .lines
            .iter()
            .map(|(lines, text)| (script.byte_range(lines), line_text(text.as_str()), false))
            .chain(
                self.bytes
                    .iter()
                    .map(|(range, text)| (range.clone(), text.as_str(), false)),
            )
            .chain(
                self.aliases
                    .iter()
                    .map(|edit| (edit.range.clone(), edit.protected.as_str(), true)),
            )
            .filter(|(range, ..)| bounds.start <= range.start && range.end <= bounds.end)
            .collect();
        edits.sort_by_key(|(range, _, alias)| {
            (range.start, range.end != range.start, *alias, range.end)
        });
        let mut out = String::with_capacity(bounds.len());
        let mut position = bounds.start;
        for (range, text, _) in edits {
            if range.start < position {
                continue;
            }
            out.push_str(&script.text[position..range.start]);
            out.push_str(text);
            let replaced = &script.text[range.clone()];
            if replaced.ends_with('\n') && !text.is_empty() && !text.ends_with('\n') {
                out.push('\n');
            }
            position = range.end;
        }
        out.push_str(&script.text[position..bounds.end]);
        out
    }
}
