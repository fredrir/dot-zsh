//! The state each shell reached, as `assets/verify.zsh` dumps it, and where
//! the bundle's differs from the sources' beyond what the build changes on
//! purpose.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use glob::Pattern;
use serde::Serialize;
use similar::{Algorithm, DiffTag, capture_diff_slices};

use crate::compile::{RESUME, eval_statement, unlisted};
use crate::diag::DumpIncomplete;
use crate::integrations::substitutes;
use crate::syntax::scan::{self, Substitution};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Dump(pub BTreeMap<String, BTreeMap<String, String>>);

impl Dump {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, DumpIncomplete> {
        let mut fields = bytes
            .split(|byte| *byte == 0)
            .map(|field| String::from_utf8_lossy(field).into_owned());
        let mut tables: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        loop {
            let (Some(table), Some(name), Some(value)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return Err(DumpIncomplete);
            };
            if table == "end" {
                return Ok(Self(tables));
            }
            tables.entry(table).or_default().insert(name, value);
        }
    }

    pub(super) fn function(&self, name: &str) -> Option<&String> {
        self.0.get("functions")?.get(name)
    }

    fn widget(&self, name: &str) -> Option<&String> {
        self.0.get("widgets")?.get(name)
    }
}

#[derive(Debug, Default)]
pub(super) struct Expected {
    pub completions: Vec<String>,
    pub ignored: Vec<Pattern>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Difference {
    pub table: String,
    pub name: String,
    pub bundle: Option<String>,
    pub sources: Option<String>,
}

const CONTEXT: usize = 20;

impl Difference {
    pub fn excerpt(&self, width: usize) -> (String, String) {
        let (Some(bundle), Some(sources)) = (&self.bundle, &self.sources) else {
            let side = |value: &Option<String>| {
                value.as_deref().map_or("(none)".to_string(), |value| {
                    cut(&visible(value.lines().next().unwrap_or("").trim()), width)
                })
            };
            return (side(&self.bundle), side(&self.sources));
        };
        let (bundle, sources): (Vec<&str>, Vec<&str>) =
            (bundle.lines().collect(), sources.lines().collect());
        let at = (0..bundle.len().max(sources.len()))
            .find(|index| bundle.get(*index) != sources.get(*index))
            .unwrap_or(0);
        let (raw_left, raw_right) = (
            bundle.get(at).copied().unwrap_or("(end)"),
            sources.get(at).copied().unwrap_or("(end)"),
        );
        let (mut left, mut right) = (raw_left.trim(), raw_right.trim());
        if left == right {
            (left, right) = (raw_left, raw_right);
        }
        let (left, right) = (visible(left), visible(right));
        let common = left
            .chars()
            .zip(right.chars())
            .take_while(|(left, right)| left == right)
            .count();
        let skip = common.saturating_sub(CONTEXT);
        let from = |text: &str| match skip {
            0 => cut(text, width),
            _ => format!(
                "...{}",
                cut(&text.chars().skip(skip).collect::<String>(), width)
            ),
        };
        (from(&left), from(&right))
    }
}

pub fn visible(text: &str) -> String {
    text.chars()
        .flat_map(|character| match character {
            '\t' => vec![character],
            character if character.is_control() => character.escape_default().collect(),
            character => vec![character],
        })
        .collect()
}

fn cut(text: &str, width: usize) -> String {
    match text.char_indices().nth(width) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_string(),
    }
}

pub(super) fn differences(bundle: &Dump, sources: &Dump, expected: &Expected) -> Vec<Difference> {
    let bundle = normalize(bundle, Some(expected));
    let sources = normalize(sources, None);
    let rerouted = rerouted(&bundle, &sources);
    let empty = BTreeMap::new();
    let tables: BTreeSet<&String> = bundle.0.keys().chain(sources.0.keys()).collect();
    let mut found = Vec::new();
    for table in tables {
        let (left, right) = (
            bundle.0.get(table).unwrap_or(&empty),
            sources.0.get(table).unwrap_or(&empty),
        );
        let names: BTreeSet<&String> = left.keys().chain(right.keys()).collect();
        for name in names {
            let (left, right) = (left.get(name), right.get(name));
            let rerouted = rerouted
                .get(table.as_str())
                .is_some_and(|names| names.contains(name));
            if !rerouted && !same(table, name, left, right, expected) {
                found.push(Difference {
                    table: table.clone(),
                    name: name.clone(),
                    bundle: left.cloned(),
                    sources: right.cloned(),
                });
            }
        }
    }
    found
}

fn normalize(dump: &Dump, expected: Option<&Expected>) -> Dump {
    let mut tables = BTreeMap::new();
    for (table, entries) in &dump.0 {
        let mut kept = BTreeMap::new();
        for (name, value) in entries.iter().filter(|(name, _)| !own(name)) {
            let value = match (table.as_str(), expected) {
                ("functions", Some(_))
                    if matches!(name.as_str(), "type" | "whence")
                        && value.contains("_dot_zsh_whence") =>
                {
                    continue;
                }
                ("parameters" | "types", None) if name == "DOT_ZSH_SKIP" => continue,
                ("parameters", Some(expected)) if name == "fpath" || name == "FPATH" => {
                    let separator = if name == "fpath" { '\n' } else { ':' };
                    value
                        .split(separator)
                        .filter(|dir| !expected.completions.iter().any(|kept| kept == dir))
                        .collect::<Vec<_>>()
                        .join(&separator.to_string())
                }
                ("zstyles", _) if name.starts_with("zle-") && name.ends_with(" widgets") => {
                    hook_order(value)
                }
                _ => value.clone(),
            };
            kept.insert(name.clone(), value);
        }
        tables.insert(table.clone(), kept);
    }
    Dump(tables)
}

fn own(name: &str) -> bool {
    name.starts_with("_dot_zsh_")
        || name.starts_with("__dzv_")
        || name == "__dz_head"
        || name.strip_prefix("__dz").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'_')
        })
}

fn hook_order(value: &str) -> String {
    let mut hooks: Vec<(u64, &str)> = value
        .lines()
        .map(|hook| {
            hook.split_once(':')
                .and_then(|(index, widget)| Some((index.parse().ok()?, widget)))
                .unwrap_or((u64::MAX, hook))
        })
        .collect();
    hooks.sort_by_key(|(index, _)| *index);
    hooks
        .into_iter()
        .map(|(_, widget)| widget)
        .collect::<Vec<_>>()
        .join("\n")
}

fn rerouted(bundle: &Dump, sources: &Dump) -> BTreeMap<&'static str, BTreeSet<String>> {
    let hooks: BTreeSet<String> = [bundle, sources].into_iter().flat_map(hooks).collect();
    let (mut widgets, mut styles) = (BTreeSet::new(), BTreeSet::new());
    for hook in hooks {
        if runs(bundle, &hook) != runs(sources, &hook) {
            continue;
        }
        for (side, other) in [(bundle, sources), (sources, bundle)] {
            widgets.extend(
                listed(side, &hook)
                    .into_iter()
                    .filter(|name| side.widget(name) == Some(name) && other.widget(name).is_none()),
            );
        }
        styles.insert(format!("{hook} widgets"));
        widgets.insert(hook);
    }
    BTreeMap::from([("widgets", widgets), ("zstyles", styles)])
}

fn hooks(dump: &Dump) -> Vec<String> {
    let widgets = dump.0.get("widgets").into_iter().flat_map(BTreeMap::keys);
    let styles = dump
        .0
        .get("zstyles")
        .into_iter()
        .flat_map(BTreeMap::keys)
        .filter_map(|name| name.strip_suffix(" widgets"));
    widgets
        .map(String::as_str)
        .chain(styles)
        .filter(|name| name.starts_with("zle-"))
        .map(str::to_string)
        .collect()
}

fn runs(dump: &Dump, hook: &str) -> Vec<String> {
    let run = |name: &str| match dump.widget(name).map(String::as_str) {
        Some("builtin") => format!(".{name}"),
        Some(value) => value.to_string(),
        None => format!("{name} (none)"),
    };
    match dump.widget(hook) {
        Some(value) if !azhw(hook, value) => vec![value.clone()],
        _ => listed(dump, hook).iter().map(|name| run(name)).collect(),
    }
}

fn listed(dump: &Dump, hook: &str) -> Vec<String> {
    match dump.widget(hook) {
        Some(value) if !azhw(hook, value) => Vec::new(),
        _ => dump
            .0
            .get("zstyles")
            .and_then(|styles| styles.get(&format!("{hook} widgets")))
            .map(|value| hook_order(value).lines().map(str::to_string).collect())
            .unwrap_or_default(),
    }
}

fn azhw(hook: &str, value: &str) -> bool {
    value.strip_prefix("user:azhw:") == Some(hook)
}

fn same(
    table: &str,
    name: &str,
    bundle: Option<&String>,
    sources: Option<&String>,
    expected: &Expected,
) -> bool {
    let ignored = || expected.ignored.iter().any(|pattern| pattern.matches(name));
    match (bundle, sources) {
        (Some(bundle), Some(sources)) if bundle == sources => true,
        (None, _) | (_, None) if table == "types" => true,
        (Some(_), Some(_)) if table == "parameters" && ignored() => true,
        (Some(_), None) if queue_residue(table, name) => true,
        _ if complist_wrapped(table, name, bundle, sources) => true,
        (Some(bundle), Some(sources)) if table == "functions" => rewritten(bundle, sources),
        _ => false,
    }
}

fn queue_residue(table: &str, name: &str) -> bool {
    match table {
        "functions" => name == "add-zle-hook-widget" || name.starts_with("azhw:"),
        "widgets" => matches!(name, "_defer_drain" | "_defer_typeahead"),
        "zstyles" => name == "zle-hook types",
        _ => false,
    }
}

fn complist_wrapped(
    table: &str,
    name: &str,
    bundle: Option<&String>,
    sources: Option<&String>,
) -> bool {
    let copy = name
        .strip_prefix("autosuggest-orig-")
        .and_then(|rest| rest.strip_suffix("-menu-select"))
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()));
    match (
        table,
        bundle.map(String::as_str),
        sources.map(String::as_str),
    ) {
        ("widgets", Some("completion:.menu-select:_main_complete"), Some(sources)) => {
            (name == "menu-select" && sources == "builtin")
                || (copy && sources == "user:_zsh_autosuggest_orig_menu-select")
        }
        ("functions", None, Some("\tzle .menu-select")) => {
            name == "_zsh_autosuggest_orig_menu-select"
        }
        _ => false,
    }
}

fn rewritten(bundle: &str, sources: &str) -> bool {
    let (bundle, sources) = (unquoted(&unwrap_natives(bundle)), unquoted(sources));
    let sources = sources.as_str();
    let substitutions = scan::scan(sources).substitutions;
    let old: Vec<&str> = lines(&bundle).iter().map(|line| line.text).collect();
    let new: Vec<Line> = lines(sources);
    let texts: Vec<&str> = new.iter().map(|line| line.text).collect();
    hunks(&old, &texts)
        .into_iter()
        .all(|(old_range, new_range)| {
            aligned(&old[old_range], &new[new_range], sources, &substitutions)
        })
}

struct Line<'a> {
    text: &'a str,
    start: usize,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    let mut start = 0;
    text.split('\n')
        .map(|line| {
            let line = Line { text: line, start };
            start += line.text.len() + 1;
            line
        })
        .filter(|line| line.start < text.len())
        .collect()
}

fn hunks(old: &[&str], new: &[&str]) -> Vec<(Range<usize>, Range<usize>)> {
    let mut hunks: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, old, new) {
        let (tag, old_range, new_range) = op.as_tag_tuple();
        if tag == DiffTag::Equal {
            continue;
        }
        match hunks.last_mut() {
            Some((last_old, last_new))
                if last_old.end == old_range.start && last_new.end == new_range.start =>
            {
                last_old.end = old_range.end;
                last_new.end = new_range.end;
            }
            _ => hunks.push((old_range, new_range)),
        }
    }
    hunks
}

fn aligned(old: &[&str], new: &[Line], text: &str, substitutions: &[Substitution]) -> bool {
    let (mut at_old, mut at_new) = (0, 0);
    while at_old < old.len() && at_new < new.len() {
        let line = &new[at_new];
        if old[at_old] == line.text || folded(old[at_old], line, substitutions) {
            at_old += 1;
        } else if let Some(taken) = inlined(&old[at_old..], line, text, substitutions) {
            at_old += taken;
        } else {
            return false;
        }
        at_new += 1;
    }
    at_old == old.len() && at_new == new.len()
}

fn folded(old: &str, line: &Line, substitutions: &[Substitution]) -> bool {
    let pieces = constant_pieces(old);
    if pieces.len() < 2 {
        return false;
    }
    let mut at = 0;
    for (index, piece) in pieces.iter().enumerate() {
        if !line.text[at..].starts_with(piece) {
            return false;
        }
        at += piece.len();
        if index + 1 == pieces.len() {
            return at == line.text.len();
        }
        let Some(end) = substitution_at(substitutions, line.start + at) else {
            return false;
        };
        at = end - line.start;
        if at > line.text.len() {
            return false;
        }
    }
    false
}

fn constant_pieces(line: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut search = 0;
    while let Some(found) = line[search..].find("${__dz") {
        let open = search + found;
        let digits = line[open + 6..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let close = open + 6 + digits;
        if digits > 0 && line[close..].starts_with('}') {
            pieces.push(&line[start..open]);
            start = close + 1;
        }
        search = close.max(open + 1);
    }
    pieces.push(&line[start..]);
    pieces
}

fn substitution_at(substitutions: &[Substitution], start: usize) -> Option<usize> {
    substitutions
        .iter()
        .filter(|substitution| substitution.range.start == start)
        .map(|substitution| substitution.range.end)
        .max()
}

fn inlined(old: &[&str], line: &Line, text: &str, substitutions: &[Substitution]) -> Option<usize> {
    let end = line.start + line.text.len();
    substitutions
        .iter()
        .filter(|substitution| {
            line.start <= substitution.range.start && substitution.range.end <= end
        })
        .filter_map(|substitution| eval_statement(text, substitution))
        .find_map(|statement| {
            let head = &text[line.start..statement.start];
            let tail = &text[statement.end..end];
            let indent = &head[..head.len() - head.trim_start().len()];
            let open = format!("{head}{{");
            let close = [
                format!("{indent}}} always {{"),
                format!("{indent}\t{RESUME} "),
                format!("{indent}}}{tail}"),
            ];
            (old.first().copied() == Some(open.as_str())).then_some(())?;
            let last = old
                .windows(close.len())
                .skip(1)
                .position(|candidate| candidate.iter().eq(close.iter()))?;
            Some(last + 1 + close.len())
        })
}

fn unquoted(body: &str) -> String {
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    for (index, character) in body.char_indices() {
        let starts = index == 0
            || matches!(
                bytes[index - 1],
                b' ' | b'\t' | b'\n' | b';' | b'|' | b'&' | b'(' | b'{'
            );
        let plain = bytes
            .get(index + 1)
            .is_some_and(|next| next.is_ascii_alphanumeric() || b"_-.+@:/%,".contains(next));
        if !(character == '\\' && starts && plain) {
            out.push(character);
        }
    }
    out
}

fn unwrap_natives(body: &str) -> String {
    let mut body = unlisted(body);
    for substitute in substitutes::substitutes() {
        let wrapped = (substitute.expansion)("\0");
        let Some((head, tail)) = wrapped.split_once('\0') else {
            continue;
        };
        let mut search = 0;
        while let Some(found) = body[search..].find(head) {
            let start = search + found;
            let inner = start + head.len();
            let end = substitution_at(&scan::scan(&body).substitutions, inner)
                .filter(|end| body[*end..].starts_with(tail));
            match end {
                Some(end) => {
                    body.replace_range(end..end + tail.len(), "");
                    body.replace_range(start..inner, "");
                    search = start;
                }
                None => search = inner,
            }
        }
    }
    body
}

#[cfg(test)]
#[path = "../../tests/unit/verify/compare_tests.rs"]
mod tests;
