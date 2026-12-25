//! The functions a change of directory runs. `cd`, `chdir`, `pushd` and
//! `popd` without `-q` call `chpwd` and then each function `chpwd_functions`
//! names, in a sourced file as at the prompt, and a name that is no function
//! is passed over. Nothing else zsh calls by name runs while startup code
//! does, but for `zsh_directory_name`: `precmd`, `preexec`, `periodic` and
//! `zshaddhistory` wait for the prompt, `auto_cd` is not applied to a word
//! of a file or a function, and `command_not_found_handler` runs in the
//! process zsh forked for the command.
//!
//! The build does not need the array's value to follow the change, only
//! every word it may hold: where paths that gave it other values have
//! joined, the hooks are the functions among the words of them all, run in
//! an order the build does not know.

use std::collections::BTreeSet;

use crate::syntax::{Assign, Operation, Part, Subscript, Value, Word};

use super::arguments::Arguments;
use super::ledger::{Namespace, Touch};
use super::{Compiler, Cx};
use crate::diag::Unknowable;
use crate::eval::expand::{self, Env, Var};
use crate::eval::options::Opt;
use crate::eval::state::{HOOK_ARRAYS, State};

const CHANGED: &str = "chpwd";
const ARRAY: &str = "chpwd_functions";

// asked for the name of a directory, and for the directory of a name
const NAMER: &str = "zsh_directory_name";
const NAMERS: &str = "zsh_directory_name_functions";

// stands for what the array held before, in a value that names it
const HELD: &str = "\u{2}held\u{2}";

struct Within<'a> {
    state: &'a State,
    array: &'a str,
}

impl Env for Within<'_> {
    fn var(&self, name: &str) -> Var {
        match name == self.array {
            true => Var::Array(vec![HELD.to_string()]),
            false => self.state.var(name),
        }
    }

    fn option(&self, option: Opt) -> Option<bool> {
        self.state.option(option)
    }
}

impl Compiler {
    /// Every word a hook array may hold behind an assignment to it, with the
    /// array's name. The value may name the array it replaces, as
    /// `chpwd_functions=(first $chpwd_functions)` does; an element assigned
    /// by a subscript is added, whatever the subscript.
    pub(super) fn held(&self, assign: &Assign) -> Option<(String, BTreeSet<String>)> {
        let name = assign.name.text();
        let (array, element) = match name.split_once('[') {
            Some((array, _)) => (array, true),
            None => (name, false),
        };
        let state = &self.progress.state;
        let before = state
            .members(array)
            .filter(|_| HOOK_ARRAYS.contains(&array))?;
        let within = Within { state, array };
        let plain = |word: &Word| {
            let parts = word.parts()?;
            names_whole(&parts.list, array, false).then_some(())
        };
        let words = match &assign.value {
            Value::Scalar(word) => {
                plain(word)?;
                vec![expand::assigned(word, &within)?]
            }
            Value::Array(words) => {
                let mut values = Vec::new();
                for word in words {
                    plain(word)?;
                    values.extend(expand::words(word, &within)?);
                }
                values
            }
        };
        let kept = element || assign.append || words.iter().any(|word| word == HELD);
        let mut members: BTreeSet<String> = words.into_iter().filter(|word| word != HELD).collect();
        if members.iter().any(|word| word.contains(HELD)) {
            return None;
        }
        if kept {
            members.extend(before);
        }
        Some((array.to_string(), members))
    }

    /// zsh calls `zsh_directory_name`, and each function
    /// `zsh_directory_name_functions` names, wherever it shortens a directory
    /// to a name or meets `~[name]`: in the `%~` of a prompt expansion, in
    /// `${(D)name}`, `print -D` and `dirs`. The build does not look for
    /// those places: once such a function may be there, it runs code at
    /// points the build does not know.
    pub(super) fn names_directories(&mut self) {
        let state = &self.progress.state;
        if self.dead || !state.knows() {
            return;
        }
        let listed = state.members(NAMERS).is_none_or(|names| !names.is_empty());
        if state.met_function(NAMER) || listed {
            self.lose(NAMER, Unknowable::Fires);
            self.unknown_code();
        }
    }

    /// A directory change: the build does not follow where to.
    pub(super) fn change_directory(&mut self, args: &[Word], cx: &Cx) {
        for name in ["PWD", "OLDPWD", "dirstack"] {
            self.touch(Touch::Define, (Namespace::Var, name.to_string()));
            self.progress.state.forget(name);
        }
        let arguments = Arguments::read(args, &self.progress.state, true);
        if arguments.flags().contains('q') && !arguments.unknown {
            return;
        }
        // the directory may not change, and then no hook runs
        let stayed = self.progress.state.clone();
        self.change_hooks(cx);
        self.progress.state.merge(&stayed);
    }

    fn change_hooks(&mut self, cx: &Cx) {
        self.hook(CHANGED, cx);
        match self.progress.state.var(ARRAY) {
            Var::Array(hooks) => hooks.iter().for_each(|hook| self.hook(hook, cx)),
            Var::Scalar(hook) => self.hook(&hook, cx),
            Var::Unset => {}
            Var::Unknown => match self.progress.state.members(ARRAY) {
                Some(members) => self.in_any_order(&members, cx),
                None => {
                    self.lose("cd", Unknowable::Parameter(ARRAY.into()));
                    self.unknown_code();
                }
            },
        }
    }

    // The functions among `names` run in an order the build does not know:
    // each may run or not, behind any of the others, until a round of them
    // leaves nothing the build did not already count on.
    fn in_any_order(&mut self, names: &BTreeSet<String>, cx: &Cx) {
        let round = |this: &mut Self| {
            for name in names {
                let passed_over = this.progress.state.clone();
                this.hook(name, cx);
                this.progress.state.merge(&passed_over);
            }
        };
        self.settle_loop(|this, _| round(this));
        round(self);
    }

    // a function zsh calls by name where there is one
    fn hook(&mut self, name: &str, cx: &Cx) {
        let each = self.each_case(name, |this| {
            this.defined_hook(name, cx);
            false
        });
        if each.is_none() {
            self.defined_hook(name, cx);
        }
    }

    fn defined_hook(&mut self, name: &str, cx: &Cx) {
        match self.callable(name) {
            Some(body) => {
                self.record_call(name);
                self.call(name, &body, &[], cx);
            }
            None if self.progress.state.opaque(name, false) => {
                self.lose(name, Unknowable::FunctionNotRead);
                self.unknown_code();
            }
            None => {}
        }
    }
}

// Whether every expansion of `array` among the parts gives its words whole,
// one to a word: `$array` and `${array[@]}` outside double quotes, and
// `"${array[@]}"` inside. A filter, a modifier or a join would give words
// the array does not hold.
fn names_whole(parts: &[Part], array: &str, quoted: bool) -> bool {
    parts.iter().all(|part| match part {
        Part::Text { .. } | Part::Quoted(_) => true,
        Part::Double(parts) => names_whole(parts, array, true),
        Part::Unknown => false,
        Part::Param(param) if param.name == array => {
            let whole = match param.subscript {
                Some(Subscript::All) => true,
                Some(Subscript::Joined) => false,
                None => !quoted,
            };
            whole && matches!(param.operation, Operation::None)
        }
        Part::Param(param) => match &param.operation {
            Operation::None | Operation::Modifiers(_) => true,
            Operation::Default { word, .. } | Operation::Alternate { word, .. } => {
                names_whole(word, array, quoted)
            }
            Operation::Filter(word) => names_whole(word, array, quoted),
            Operation::Index(index) => names_whole(&index.word, array, quoted),
        },
    })
}
