//! Command substitutions, `$0` references and reads of `commands` in parsed
//! statements, by byte offset.

use std::ops::Range;

use super::script;
use super::tree::{List, all_words};

pub(crate) use super::tree::{Substitution, ZeroForm, ZeroRef};

#[derive(Debug, Default)]
pub(crate) struct Scan {
    pub substitutions: Vec<Substitution>,
    pub zero_refs: Vec<ZeroRef>,
    /// Reads of an element of `commands` in the statements' own words, not in
    /// a command substitution of theirs.
    pub command_refs: Vec<Range<usize>>,
    /// Whether an expansion in the statements' own words assigns a parameter.
    pub assigns: bool,
    nested: bool,
}

pub(crate) fn scan(text: &str) -> Scan {
    script::parse(text).map_or_else(|_| Scan::default(), |program| within(&program.lists, 0))
}

pub(crate) fn within(lists: &[List], base: usize) -> Scan {
    let mut scan = Scan::default();
    scan.lists(lists, base);
    scan
}

impl Scan {
    fn lists(&mut self, lists: &[List], base: usize) {
        all_words(lists, &mut |word| {
            let expansions = word.expansions();
            self.zero_refs
                .extend(expansions.zero_refs.iter().map(|zero| ZeroRef {
                    range: zero.range.start - base..zero.range.end - base,
                    ..zero.clone()
                }));
            if !self.nested {
                self.assigns |= !expansions.assigned.is_empty();
                self.command_refs.extend(
                    expansions
                        .command_refs
                        .iter()
                        .map(|range| range.start - base..range.end - base),
                );
            }
            let nested = std::mem::replace(&mut self.nested, true);
            for substitution in &expansions.substitutions {
                self.substitutions.push(Substitution {
                    range: substitution.range.start - base..substitution.range.end - base,
                    inner: substitution.inner.start - base..substitution.inner.end - base,
                    ..substitution.clone()
                });
                self.lists(&substitution.body.lists, base);
            }
            for process in &expansions.processes {
                self.lists(&process.lists, base);
            }
            self.nested = nested;
        });
    }
}

#[cfg(test)]
#[path = "../../tests/unit/syntax/scan_tests.rs"]
mod tests;
