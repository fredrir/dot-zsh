use super::{Entry, Seen, Table};
use crate::syntax::edits::Edit;
use crate::syntax::lexer::{Word, value_words};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Left {
    pub name: String,
    pub reason: &'static str,
}

#[derive(Clone, Copy)]
struct Position {
    command: bool,
    eligible: bool,
}

pub(crate) fn mentioned(text: &str, words: &[Word], table: &Table, seen: &Seen) -> bool {
    table.any
        || seen.any
        || words.iter().filter(|word| word.plain).any(|word| {
            let name = &text[word.range.clone()];
            let suffix = name.rfind('.').map(|dot| &name[dot + 1..]);
            table.names.contains_key(name)
                || seen.regular.contains(name)
                || seen.global.contains(name)
                || suffix.is_some_and(|suffix| {
                    table.suffixes.contains_key(suffix) || seen.suffixes.contains(suffix)
                })
        })
}

pub(crate) fn mentioned_anywhere(text: &str, table: &Table, seen: &Seen) -> bool {
    table.any
        || seen.any
        || table
            .names
            .keys()
            .chain(table.suffixes.keys())
            .chain(seen.names())
            .any(|name| text.contains(name.as_str()))
}

pub(crate) fn plan(
    text: &str,
    words: &[Word],
    table: &Table,
    seen: &Seen,
) -> Result<Vec<Edit>, Left> {
    let mut edits = Vec::new();
    let mut eligible = false;
    for word in words {
        let position = Position {
            command: word.command,
            eligible: word.command || eligible,
        };
        eligible = false;
        if !word.plain {
            continue;
        }
        let name = &text[word.range.clone()];
        if word.function {
            if table.any || table.names.contains_key(name) {
                return Err(Left {
                    name: name.to_string(),
                    reason: "names a function",
                });
            }
            continue;
        }
        match expand(name, position, table, seen, &mut Vec::new())? {
            Some((expanded, protected, trailing)) => {
                eligible = trailing;
                edits.push(Edit {
                    range: word.range.clone(),
                    expanded,
                    protected,
                });
            }
            None if guarded(name, position, seen) => edits.push(Edit {
                range: word.range.clone(),
                expanded: name.to_string(),
                protected: format!("\\{name}"),
            }),
            None => {}
        }
    }
    Ok(edits)
}

fn expand(
    name: &str,
    position: Position,
    table: &Table,
    seen: &Seen,
    in_use: &mut Vec<String>,
) -> Result<Option<(String, String, bool)>, Left> {
    if in_use.iter().any(|used| used == name) {
        return Ok(None);
    }
    let Some((text, suffix)) = definition(name, position, table)? else {
        return Ok(None);
    };
    let Some(words) = value_words(&text) else {
        return Err(Left {
            name: name.to_string(),
            reason: "value is not one command of plain words",
        });
    };
    in_use.push(suffix.unwrap_or(name).to_string());
    let (mut expanded, mut protected, mut trailing) =
        expand_words(&text, &words, position, table, seen, in_use)?;
    in_use.pop();
    if suffix.is_some() {
        let original = if guarded(
            name,
            Position {
                command: false,
                eligible: false,
            },
            seen,
        ) {
            format!("\\{name}")
        } else {
            name.to_string()
        };
        expanded = format!("{expanded} {name}");
        protected = format!("{protected} {original}");
        trailing = false;
    }
    Ok(Some((expanded, protected, trailing)))
}

fn definition<'a>(
    name: &'a str,
    position: Position,
    table: &Table,
) -> Result<Option<(String, Option<&'a str>)>, Left> {
    let left = |reason| {
        Err(Left {
            name: name.to_string(),
            reason,
        })
    };
    let suffix = name
        .rfind('.')
        .filter(|dot| *dot > 0 && *dot + 1 < name.len())
        .map(|dot| &name[dot + 1..]);
    let entry = table.names.get(name);
    let suffix_entry = suffix
        .filter(|_| position.command)
        .and_then(|suffix| table.suffixes.get(suffix));
    let candidate = table.any
        || entry.is_some_and(|entry| entry.global() != Some(false))
        || (position.eligible && entry.is_some())
        || (entry.is_none() && suffix_entry.is_some());
    if !candidate {
        return Ok(None);
    }
    match table.option {
        Some(false) => return Ok(None),
        None => return left("aliases option not known on every path"),
        Some(true) => {}
    }
    if table.any {
        return left("set by code the build does not follow");
    }
    match (entry, suffix_entry) {
        (Some(Entry::Unknown { .. }), _) | (None, Some(Entry::Unknown { .. })) => {
            left("not known on every path")
        }
        (Some(Entry::Known { text, .. }), _) => Ok(Some((text.clone(), None))),
        (None, Some(Entry::Known { text, .. })) => Ok(Some((text.clone(), suffix))),
        (None, None) => Ok(None),
    }
}

fn expand_words(
    text: &str,
    words: &[Word],
    position: Position,
    table: &Table,
    seen: &Seen,
    in_use: &mut Vec<String>,
) -> Result<(String, String, bool), Left> {
    let mut expanded = String::new();
    let mut protected = String::new();
    let mut at = 0;
    let mut eligible = false;
    let mut trailing = text.ends_with([' ', '\t']);
    for word in words {
        let inner = Position {
            command: position.command && word.command,
            eligible: (position.eligible && word.command) || eligible,
        };
        eligible = false;
        let between = &text[at..word.range.start];
        expanded.push_str(between);
        protected.push_str(between);
        let piece = &text[word.range.clone()];
        let found = if word.plain {
            expand(piece, inner, table, seen, in_use)?
        } else {
            None
        };
        match found {
            Some((inner_expanded, inner_protected, inner_trailing)) => {
                expanded.push_str(&inner_expanded);
                protected.push_str(&inner_protected);
                eligible = inner_trailing;
                if word.range.end == text.len() {
                    trailing |= inner_trailing;
                }
            }
            None => {
                expanded.push_str(piece);
                if word.plain && guarded(piece, inner, seen) {
                    protected.push('\\');
                }
                protected.push_str(piece);
            }
        }
        at = word.range.end;
    }
    expanded.push_str(&text[at..]);
    protected.push_str(&text[at..]);
    Ok((expanded, protected, trailing))
}

fn guarded(name: &str, position: Position, seen: &Seen) -> bool {
    let suffix = name
        .rfind('.')
        .filter(|dot| *dot > 0)
        .map(|dot| &name[dot + 1..]);
    seen.global.contains(name)
        || (position.eligible && seen.regular.contains(name))
        || (position.command && suffix.is_some_and(|suffix| seen.suffixes.contains(suffix)))
}

pub(crate) fn apply(text: &str, edits: &[Edit], protected: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for edit in edits {
        out.push_str(&text[at..edit.range.start]);
        out.push_str(if protected {
            &edit.protected
        } else {
            &edit.expanded
        });
        at = edit.range.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
#[path = "../../../tests/unit/eval/alias/plan_tests.rs"]
mod tests;
