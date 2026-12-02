use std::ops::{Range, RangeInclusive};

use super::script::Script;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edit {
    pub range: Range<usize>,
    pub expanded: String,
    pub protected: String,
}

impl Edit {
    #[must_use]
    pub(crate) fn shifted(&self, base: usize) -> Edit {
        Edit {
            range: self.range.start + base..self.range.end + base,
            ..self.clone()
        }
    }

    #[must_use]
    pub(crate) fn shifted_back(&self, base: usize) -> Edit {
        Edit {
            range: self.range.start - base..self.range.end - base,
            ..self.clone()
        }
    }
}

#[derive(Default)]
pub(crate) struct Edits {
    lines: Vec<(RangeInclusive<usize>, String)>,
    bytes: Vec<(Range<usize>, String)>,
    pub aliases: Vec<Edit>,
    pub alias_done: Vec<Range<usize>>,
    pub functions: Vec<Range<usize>>,
    pub zero_done: Vec<usize>,
    pub returns_rewritten: usize,
    pub returns_omitted: usize,
}

impl Edits {
    pub(crate) fn replace_lines(&mut self, lines: RangeInclusive<usize>, text: String) {
        self.lines.push((lines, text));
    }

    pub(crate) fn replace_bytes(&mut self, range: Range<usize>, text: String) {
        self.bytes.push((range, text));
    }

    pub(crate) fn len(&self) -> usize {
        self.lines.len() + self.bytes.len()
    }

    pub(crate) fn mark(&self) -> (usize, usize, usize) {
        (self.lines.len(), self.bytes.len(), self.alias_done.len())
    }

    pub(crate) fn replaced_since(&self, mark: (usize, usize, usize)) -> bool {
        self.lines.len() > mark.0 || self.bytes.len() > mark.1
    }

    pub(crate) fn handled_since(
        &self,
        script: &Script,
        mark: (usize, usize, usize),
    ) -> Vec<Range<usize>> {
        let (lines, bytes, done) = mark;
        self.lines[lines..]
            .iter()
            .map(|(lines, _)| script.byte_range(lines))
            .chain(self.bytes[bytes..].iter().map(|(range, _)| range.clone()))
            .chain(self.alias_done[done..].iter().cloned())
            .collect()
    }

    pub(crate) fn in_function(&self, offset: usize) -> bool {
        self.functions.iter().any(|range| range.contains(&offset))
    }

    pub(crate) fn render(&self, script: &Script) -> String {
        self.render_with(script, 0..script.text.len(), |text| text)
    }

    pub(crate) fn render_within(&self, script: &Script, bounds: Range<usize>) -> String {
        self.render_with(script, bounds, |text| text)
    }

    pub(crate) fn skeleton(&self, script: &Script) -> String {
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
