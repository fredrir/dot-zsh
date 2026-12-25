//! Snapshots of the option table: running them restores options and nothing else.

use crate::syntax::{Operation, Part, Subscript, Value, Word};

use super::Compiler;
use super::ledger::{ANY, Namespace, Touch};
use crate::eval::options::{self, Held, Snapshot, TableRead};
use crate::syntax::script;
use crate::syntax::walk;

const TABLE: char = '\u{1}';

impl Compiler {
    pub(super) fn take_snapshot(&mut self, name: &str, value: &Value) {
        let word = match value {
            Value::Scalar(word) => word,
            Value::Array(words) => match words.as_slice() {
                [word] => word,
                _ => return,
            },
        };
        let Some(held) = snapshot_held(word.text()) else {
            return;
        };
        let state = &mut self.progress.state;
        let snapshot = Snapshot {
            held,
            options: state.options.clone(),
            aliases: state.alias_table.option,
        };
        state.set_snapshot(name, snapshot);
        self.progress.ledger.mark_snapshot(name);
    }

    pub(super) fn restored(&mut self, args: &[Word], wanted: impl Fn(Held) -> bool) -> bool {
        let state = &self.progress.state;
        let snapshots: Option<Vec<(String, Snapshot)>> = args
            .iter()
            .map(|arg| {
                let name = referenced(arg)?;
                let snapshot = state
                    .snapshot(&name)
                    .filter(|snapshot| wanted(snapshot.held))
                    .cloned()?;
                Some((name, snapshot))
            })
            .collect();
        let Some(snapshots) = snapshots.filter(|snapshots| !snapshots.is_empty()) else {
            return false;
        };
        let whole = match snapshots.as_slice() {
            [(name, snapshot)] => {
                let (Held::RestoringCode(table) | Held::OptionNames(table)) = snapshot.held;
                (table == TableRead::AllStates).then(|| name.clone())
            }
            _ => None,
        };
        for (_, snapshot) in snapshots {
            let (Held::RestoringCode(table) | Held::OptionNames(table)) = snapshot.held;
            let state = &mut self.progress.state;
            state.options.restore(&snapshot.options, table);
            let option = &mut state.alias_table.option;
            *option = match (table, snapshot.aliases) {
                (TableRead::AllStates, saved) | (_, saved @ None) => saved,
                (TableRead::OnNames, Some(true)) | (TableRead::OffNames, Some(false)) => {
                    snapshot.aliases
                }
                (TableRead::OnNames | TableRead::OffNames, Some(_)) => *option,
            };
        }
        if !whole.is_some_and(|name| self.progress.ledger.undo_snapshot(&name)) {
            self.touch(Touch::Define, (Namespace::Option, ANY.to_string()));
        }
        true
    }
}

fn snapshot_held(text: &str) -> Option<Held> {
    let (template, table) = table_template(text)?;
    let template = template
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .filter(|inner| !inner.contains(['"', '\\']))
        .unwrap_or(&template);
    if template == TABLE.to_string() {
        return Some(Held::OptionNames(table));
    }
    let sample = match table {
        TableRead::AllStates => "zle on",
        TableRead::OnNames | TableRead::OffNames => "zle",
    };
    let program = script::parse(&template.replace(TABLE, sample)).ok()?;
    let [list] = program.lists.as_slice() else {
        return None;
    };
    let simple = walk::sole_simple(list).filter(|simple| simple.redirects.is_empty())?;
    let plain = |word: &Word| word.text().bytes().all(|byte| byte.is_ascii_alphanumeric());
    let restores = match (simple.assigns.as_slice(), simple.words.as_slice(), table) {
        ([assign], [], TableRead::AllStates) => {
            assign.name.text() == "options"
                && !assign.append
                && matches!(&assign.value, Value::Array(values) if values.iter().all(plain))
        }
        ([], [command, names @ ..], TableRead::OnNames) => {
            command.text() == "setopt" && names.iter().all(plain)
        }
        ([], [command, names @ ..], TableRead::OffNames) => {
            command.text() == "unsetopt" && names.iter().all(plain)
        }
        _ => false,
    };
    restores.then_some(Held::RestoringCode(table))
}

fn table_template(text: &str) -> Option<(String, TableRead)> {
    let mut out = String::new();
    let mut found = None;
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let end = braced_end(tail)?;
        let table = options::table_read(&tail[..end])?;
        if found.is_some_and(|found| found != table) {
            return None;
        }
        found = Some(table);
        out.push(TABLE);
        rest = &tail[end..];
    }
    out.push_str(rest);
    (!out.contains('`')).then_some(())?;
    Some((out, found?))
}

fn braced_end(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            '{' => depth += 1,
            '}' if depth == 1 => return Some(at + 1),
            '}' => depth = depth.checked_sub(1)?,
            _ if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

fn referenced(word: &Word) -> Option<String> {
    let parts = word.parts()?;
    let param = match parts.list.as_slice() {
        [Part::Param(param)] => param,
        [Part::Double(inner)] => match inner.as_slice() {
            [Part::Param(param)] => param,
            _ => return None,
        },
        _ => return None,
    };
    let plain = matches!(param.operation, Operation::None)
        && matches!(param.subscript, None | Some(Subscript::All));
    plain.then(|| param.name.clone())
}
