//! Assignments to the search path that name the path they replace:
//! `path=($dir $path)`, `export PATH="$dir:$PATH"`, `path+=($dir)`. The build
//! does not know what the path held before, but it knows where the new
//! directories stand around it, which is what looking a command up asks.
//! Only a plain `$path` or `$PATH` is followed this way: a subscript, a
//! filter or a modifier on it gives a value the build does not know.

use crate::syntax::{Operation, Part, Value, Word};

use super::Compiler;
use super::simple::append;
use crate::eval::expand::{self, Env, Var};
use crate::eval::options::Opt;
use crate::eval::search::Search;
use crate::eval::state::State;

struct Around<'a> {
    state: &'a State,
    search: &'a Search,
}

impl Env for Around<'_> {
    fn var(&self, name: &str) -> Var {
        match name {
            "path" | "PATH" => self.search.marked(name),
            _ => self.state.var(name),
        }
    }

    fn option(&self, option: Opt) -> Option<bool> {
        self.state.option(option)
    }
}

impl Compiler {
    /// The search path an assignment to `path` or `PATH` makes of the one
    /// before it.
    pub(super) fn searched(&self, name: &str, value: &Value, appended: bool) -> Option<Search> {
        let state = &self.progress.state;
        let search = state.search().filter(|_| matches!(name, "path" | "PATH"))?;
        let around = Around { state, search };
        let plain = |word: &Word| {
            let named = word.parts().is_some_and(|parts| plainly_named(&parts.list));
            named.then_some(())
        };
        let value = match value {
            Value::Scalar(word) => {
                plain(word)?;
                Var::Scalar(expand::assigned(word, &around)?)
            }
            Value::Array(words) => {
                let mut values = Vec::new();
                for word in words {
                    plain(word)?;
                    values.extend(expand::words(word, &around)?);
                }
                Var::Array(values)
            }
        };
        let value = match appended {
            true => append(around.var(name), value),
            false => value,
        };
        search.assigned(&value)
    }

    /// The same for `PATH=value` as an operand of `export` or `typeset`.
    pub(super) fn searched_operand(&self, name: &str, operand: &Word) -> Option<Search> {
        let (_, value) = operand.split_at_equals()?;
        let scalar = !value.text().starts_with('(');
        self.searched(name, &Value::Scalar(value), false)
            .filter(|_| scalar)
    }
}

fn plainly_named(parts: &[Part]) -> bool {
    parts.iter().all(|part| match part {
        Part::Text { .. } | Part::Quoted(_) => true,
        Part::Double(parts) => plainly_named(parts),
        Part::Unknown => false,
        Part::Param(param) => {
            let nested = match &param.operation {
                Operation::None | Operation::Modifiers(_) => true,
                Operation::Default { word, .. } | Operation::Alternate { word, .. } => {
                    plainly_named(word)
                }
                Operation::Filter(word) => plainly_named(word),
                Operation::Index(index) => plainly_named(&index.word),
            };
            let searched = matches!(param.name.as_str(), "path" | "PATH");
            nested && (!searched || matches!(param.operation, Operation::None))
        }
    })
}
