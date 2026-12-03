//! Command substitutions and `$0` references in parsed statements, by byte offset.

use super::script;
use super::tree::{List, all_words};

pub(crate) use super::tree::{Substitution, ZeroForm, ZeroRef};

#[derive(Debug, Default)]
pub(crate) struct Scan {
    pub substitutions: Vec<Substitution>,
    pub zero_refs: Vec<ZeroRef>,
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
        });
    }
}

#[cfg(test)]
#[path = "../../tests/unit/syntax/scan_tests.rs"]
mod tests;
