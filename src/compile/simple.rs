use crate::syntax::{Assign, Command, List, Simple, Value, Word};

use super::arguments::{self, Arguments, runs_command};
use super::effects::unknown_parameters;
use super::ledger::{ANY, Key, Namespace, Touch};
use super::rules::{self, Helper};
use super::{Compiler, Cx, Mode};
use crate::diag::{Declined, Unknowable};
use crate::eval::expand::{self, Env, Var};
use crate::eval::options::{Held, TableRead};
use crate::eval::state::{Attribute, State};
use crate::integrations::compinit;
use crate::syntax::known::Known;
use crate::syntax::{script, walk};

impl Compiler {
    pub(super) fn simple(
        &mut self,
        simple: &Simple,
        rewrite: bool,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        if self.aliased(simple, cx) {
            return (None, false);
        }
        let refused = self.command_may_stop(simple);
        let expansions = self.record_expansions(simple);
        self.apply(&expansions);
        // an expansion in front of the refused word has assigned by then
        if refused && !expansions.is_empty() {
            self.may_stop();
        }
        if simple.words.is_empty() {
            for assign in &simple.assigns {
                self.assignment_may_stop(assign);
                self.assign(assign, false);
            }
            return (None, false);
        }
        let saved: Vec<(String, Var)> = simple
            .assigns
            .iter()
            .map(|assign| {
                let name = assign.name.text().to_string();
                let value = self.progress.state.var(&name);
                (name, value)
            })
            .collect();
        for assign in &simple.assigns {
            self.assignment_may_stop(assign);
            self.assign(assign, false);
        }
        let result = self.run(simple, rewrite, cx);
        for (name, value) in saved {
            self.progress.state.set(&name, value);
        }
        result
    }

    fn run(&mut self, simple: &Simple, rewrite: bool, cx: &Cx) -> (Option<String>, bool) {
        self.command_may_return(simple, cx);
        let Some(invoked) = self.invoked(simple) else {
            return (None, false);
        };
        let Some(first) = invoked.first() else {
            return (None, false);
        };
        let name =
            expand::arg(first, &self.progress.state).unwrap_or_else(|| first.text().to_string());
        if let Some(ends) = self.either(simple, &name, cx) {
            return (None, ends);
        }
        let rewrite = rewrite && simple.assigns.is_empty() && simple.redirects.is_empty();
        let args = &invoked[1..];
        let aliases_applied = invoked.len() == simple.words.len() && self.alias_call(&name, args);
        let callable = self.callable(&name);
        let builtin = callable.is_none() && !self.progress.state.opaque(&name, false);
        if builtin {
            self.table_command(&name, args);
        }
        if builtin && matches!(name.as_str(), "cd" | "chdir" | "pushd" | "popd") {
            self.change_directory(args, cx);
            return (None, false);
        }
        let effects = match callable {
            Some(_) => self.record_call(&name),
            None => self.record_command(&name, args, aliases_applied),
        };
        let in_function = cx.mode == Mode::Function || self.progress.state.in_function();
        self.sticky.emulation_changed |= walk::sets_emulation(simple, in_function);
        // a function the build knows of by the name of one of these builtins is what zsh runs
        let function = callable.is_some() || self.progress.state.opaque(&name, true);
        let command = Known::parse(&name).filter(|command| !(function && command.ends_or_reads()));
        self.alias_option(command, args);
        if let Some(helper) = Helper::parse(&name) {
            if self.helper_matches(helper) {
                return self.helper(helper, args, rewrite, cx);
            }
            if helper.folds() {
                self.helper_ok(helper);
            }
        }
        if walk::ends_shell(simple) {
            self.record_end();
        }
        match command {
            Some(Known::Return) => {
                self.leaves();
                (None, true)
            }
            Some(Known::Exit) => (None, true),
            Some(Known::Break | Known::Continue) => {
                let count = self.loop_count(args);
                (None, self.leave_loops(&name, count))
            }
            Some(Known::Source) => rules::source(self, args, rewrite, cx),
            Some(Known::Eval) => rules::eval(self, simple, args, rewrite, cx),
            Some(Known::Emulate) => {
                if cx.scope.startup {
                    self.progress.refusals.push(Declined::Emulate);
                }
                self.emulate(args, &effects);
                (None, false)
            }
            Some(Known::Command) if args.first().is_some_and(|arg| arg.text() == "rm") => (
                rules::remove(walk::invoked(&walk::words(simple)), rewrite),
                false,
            ),
            Some(Known::Compinit) if callable.is_none() => {
                self.sticky.dumps.extend(self.dump_place(args));
                self.builtin(command, args, reserved(simple), &effects);
                (self.checked_compinit(simple, rewrite, cx), false)
            }
            command => {
                match callable {
                    Some(body) => self.call(&name, &body, args, cx),
                    None if name == "shift" => self.shift(args, &effects),
                    None => self.builtin(command, args, reserved(simple), &effects),
                }
                if command == Some(Known::Trap) && builtin {
                    self.signal_trap(args, cx);
                }
                (None, walk::ends_shell(simple))
            }
        }
    }

    // A name the paths that lead here do not agree on: a function on some of
    // them, or one of several. The command runs once for each body the name
    // may have and once for the name with no function, and the paths join
    // behind it. Tells whether every one of them ended the code around it.
    fn either(&mut self, simple: &Simple, name: &str, cx: &Cx) -> Option<bool> {
        let perhaps = self.progress.state.perhaps(name)?.clone();
        let before = self.progress.state.clone();
        let absent = perhaps.absent.then_some(None);
        let mut after: Option<State> = None;
        let mut ends = true;
        for case in perhaps.bodies.into_iter().map(Some).chain(absent) {
            self.progress.state = before.clone();
            match case {
                Some(body) => self.progress.state.define_function(name, body),
                None => self.progress.state.remove_function(name),
            }
            let (_, ended) = self.run(simple, false, cx);
            ends &= ended;
            match &mut after {
                _ if ended => {}
                Some(joined) => joined.merge(&self.progress.state),
                None => after = Some(self.progress.state.clone()),
            }
        }
        if let Some(after) = after {
            self.progress.state = after;
        }
        Some(ends)
    }

    pub(super) fn checked_compinit(
        &mut self,
        simple: &Simple,
        rewrite: bool,
        cx: &Cx,
    ) -> Option<String> {
        let state = &self.progress.state;
        let shipped = state.opaque("compinit", true) && !state.functions.contains_key("compinit");
        let bare = simple.assigns.is_empty() && simple.redirects.is_empty();
        if !(rewrite && shipped && bare) || cx.analysis {
            return None;
        }
        let text = compinit::guarded(&walk::words(simple), self.getent())?;
        self.use_helper(compinit::HELPERS);
        Some(text)
    }

    /// Whether `getent` is a command here, which `compaudit` asks the command
    /// table; `None` where the build leaves that lookup to zsh.
    pub(super) fn getent(&self) -> Option<bool> {
        let listed = self.progress.state.listed("getent")?;
        Some(listed.is_some())
    }

    // precommand modifiers are the leading words that expand to one, however they are spelled
    fn invoked<'a>(&mut self, simple: &'a Simple) -> Option<&'a [Word]> {
        let state = &self.progress.state;
        let modifiers: Vec<String> = simple
            .words
            .iter()
            .map_while(|word| expand::arg(word, state).filter(|value| walk::modifies(value)))
            .collect();
        let rest = &simple.words[modifiers.len()..];
        let unglobbed = modifiers.iter().any(|modifier| modifier == "noglob");
        if unglobbed && !self.takes_a_number(rest) {
            self.forget(&[List::of(Command::Simple(simple.clone()))]);
            return None;
        }
        Some(rest)
    }

    // `return`, `exit`, `break` and `continue` take a number and no pattern: `noglob` changes nothing in them
    fn takes_a_number(&self, words: &[Word]) -> bool {
        let name = words
            .first()
            .and_then(|word| expand::arg(word, &self.progress.state));
        matches!(
            name.as_deref().and_then(Known::parse),
            Some(Known::Return | Known::Exit | Known::Break | Known::Continue)
        )
    }

    // how many loops `break` and `continue` leave: one, or the count they are given
    fn loop_count(&self, args: &[Word]) -> Option<usize> {
        match arguments::constants(args, &self.progress.state).as_slice() {
            [] => Some(1),
            [Some(count)] => count.parse().ok().filter(|count| *count > 0),
            _ => None,
        }
    }

    fn builtin(
        &mut self,
        command: Option<Known>,
        args: &[Word],
        reserved: bool,
        effects: &[(Touch, Key)],
    ) {
        match command {
            Some(command @ (Known::Alias | Known::Unalias | Known::Disable | Known::Enable)) => {
                self.alias_command(command, args);
                if matches!(command, Known::Alias | Known::Unalias)
                    && self.progress.ledger.collecting().is_none()
                {
                    self.track_aliases(command, args);
                }
                self.apply(effects);
                self.switch_functions(command, args);
            }
            Some(Known::Unset) => self.unset(args),
            Some(Known::Unfunction) => self.unfunction(args),
            Some(Known::Zstyle) => self.zstyle_command(args, effects),
            Some(command @ (Known::Setopt | Known::Unsetopt)) => {
                let names = match command {
                    Known::Setopt => Held::OptionNames(TableRead::OnNames),
                    _ => Held::OptionNames(TableRead::OffNames),
                };
                if !self.restored(args, |held| held == names) {
                    let values = self.values(args);
                    self.progress.state.options.command(command, &values);
                }
            }
            Some(Known::Set) => self.set(args),
            Some(Known::AddZshHook) => self.add_zsh_hook(args, effects),
            Some(command) if command.declares() => self.declare(command, args, reserved),
            _ => self.apply(effects),
        }
    }

    fn values(&self, args: &[Word]) -> Vec<Option<String>> {
        args.iter()
            .map(|arg| expand::arg(arg, &self.progress.state))
            .collect()
    }

    fn zstyle_command(&mut self, args: &[Word], effects: &[(Touch, Key)]) {
        let all = self.values(args);
        let values: Vec<String> = all.iter().flatten().cloned().collect();
        if values.len() >= 2 && values[0].starts_with(":omz:") && values[1] == "aliases" {
            self.progress.state.omz_alias_styles = true;
        }
        self.apply(effects);
        match all.as_slice() {
            _ if values.len() == args.len() => self.zstyle_lookup(&values),
            [Some(first), style, ..] if !first.starts_with('-') => {
                self.progress.state.define_style(style.as_deref());
            }
            [None, ..] => self.progress.state.define_style(None),
            _ => {}
        }
    }

    fn helper(
        &mut self,
        helper: Helper,
        args: &[Word],
        rewrite: bool,
        cx: &Cx,
    ) -> (Option<String>, bool) {
        let (text, ended) = match helper {
            Helper::CachedEval => rules::cached_eval(self, args, rewrite, cx),
            Helper::AddPath | Helper::AddPluginPath | Helper::AddPlugins | Helper::AddFpath => {
                rules::helper(self, helper, args, rewrite)
            }
            Helper::OmzSource => rules::omz_source(self, args, rewrite, cx),
            Helper::Defer => {
                let code = self.record_queued(args);
                (self.queue_source(args, code, rewrite, cx), false)
            }
            Helper::HasCmd => (None, false),
        };
        // the helper's own lookup filled zsh's table of commands
        let asked = matches!(helper, Helper::CachedEval | Helper::AddPlugins);
        let filled = self.sticky.table_shown && asked;
        let text = text.map(|text| match filled {
            true => format!(": ${{+commands[:]}}\n{text}"),
            false => text,
        });
        (text, ended)
    }

    fn track_aliases(&mut self, command: Known, args: &[Word]) {
        let values: Vec<String> = args
            .iter()
            .filter_map(|arg| expand::arg(arg, &self.progress.state))
            .collect();
        let flags: String = values
            .iter()
            .filter(|value| value.starts_with('-'))
            .flat_map(|value| value.chars().skip(1))
            .collect();
        let operands = values.iter().filter(|value| !value.starts_with(['-', '+']));
        match command {
            _ if flags.contains('s') => {}
            Known::Alias => self
                .progress
                .state
                .aliases
                .extend(operands.filter_map(|value| Some(value.split_once('=')?.0.to_string()))),
            _ if flags.contains(['a', 'm']) => self.progress.state.aliases.clear(),
            _ => operands.for_each(|name| {
                self.progress.state.aliases.remove(name);
            }),
        }
    }

    fn unset(&mut self, args: &[Word]) {
        let arguments = Arguments::read(args, &self.progress.state, false);
        if arguments.unknown {
            self.progress.state.forget_vars();
            self.progress.state.forget_functions();
            return;
        }
        let flags = arguments.flags();
        if flags.contains('f') {
            self.unfunction_named(&arguments);
            return;
        }
        for operand in &arguments.operands {
            let state = &mut self.progress.state;
            match operand.value.clone() {
                None => state.forget_vars(),
                Some(pattern) if flags.contains('m') => match glob::Pattern::new(&pattern) {
                    Ok(pattern) => state.unset_matching(|name| pattern.matches(name)),
                    Err(_) => state.forget_vars(),
                },
                Some(name) => match name.split_once('[') {
                    Some(("functions", key)) => {
                        let key = key.strip_suffix(']').unwrap_or(key);
                        state.remove_function(key);
                    }
                    Some((base, _)) => state.forget(base),
                    None => state.set(&name, Var::Unset),
                },
            }
        }
    }

    // `disable -f` takes a function away; `enable -f` brings back one the build no longer holds
    fn switch_functions(&mut self, command: Known, args: &[Word]) {
        let arguments = Arguments::read(args, &self.progress.state, true);
        let named = arguments.flags().contains('f') || arguments.unknown;
        match command {
            Known::Disable if named => self.unfunction_named(&arguments),
            Known::Enable if named => self.enable_named(&arguments),
            _ => {}
        }
    }

    fn enable_named(&mut self, arguments: &Arguments) {
        let pattern = arguments.unknown || arguments.flags().contains('m');
        for operand in &arguments.operands {
            match &operand.value {
                Some(name) if !pattern => self.progress.state.define_opaque(name),
                _ => return self.progress.state.forget_functions(),
            }
        }
        if arguments.unknown {
            self.progress.state.forget_functions();
        }
    }

    fn unfunction(&mut self, args: &[Word]) {
        let arguments = Arguments::read(args, &self.progress.state, false);
        self.unfunction_named(&arguments);
    }

    // a name or pattern the build cannot compute may be any function
    fn unfunction_named(&mut self, arguments: &Arguments) {
        let pattern = arguments.flags().contains('m');
        if arguments.unknown {
            return self.progress.state.forget_functions();
        }
        for operand in &arguments.operands {
            let functions = self.progress.state.functions.keys().cloned();
            let removed: Vec<String> = match (operand.value.clone(), pattern) {
                (None, _) => return self.progress.state.forget_functions(),
                (Some(name), false) => vec![name],
                (Some(text), true) => match glob::Pattern::new(&text) {
                    Ok(pattern) => functions.filter(|name| pattern.matches(name)).collect(),
                    Err(_) => return self.progress.state.forget_functions(),
                },
            };
            for name in removed {
                self.progress.state.remove_function(&name);
                self.progress.alias_bodies.remove(&name);
            }
        }
    }

    fn shift(&mut self, args: &[Word], effects: &[(Touch, Key)]) {
        let count = |value: &String| value.bytes().all(|byte| byte.is_ascii_digit());
        let values = arguments::constants(args, &self.progress.state);
        let arrays = values.iter().flatten().any(|value| !count(value));
        if !arrays || values.contains(&None) {
            self.progress.state.set_positional(None);
        }
        self.apply(effects);
    }

    fn add_zsh_hook(&mut self, args: &[Word], effects: &[(Touch, Key)]) {
        let Some(values) = self
            .values(args)
            .into_iter()
            .collect::<Option<Vec<String>>>()
        else {
            return self.apply(effects);
        };
        let flags: String = values
            .iter()
            .filter(|value| value.starts_with(['-', '+']))
            .flat_map(|value| value.chars().skip(1))
            .collect();
        let [hook, function] = values
            .iter()
            .filter(|value| !value.starts_with('-'))
            .collect::<Vec<_>>()[..]
        else {
            return;
        };
        if flags.contains(['L', 'h']) {
            return;
        }
        let name = format!("{hook}_functions");
        let mut hooks = match self.progress.state.var(&name) {
            Var::Array(hooks) => hooks,
            Var::Scalar(hook) => vec![hook],
            Var::Unset => Vec::new(),
            Var::Unknown => return self.apply(effects),
        };
        let state = &mut self.progress.state;
        match flags.contains(['d', 'D']) {
            true if flags.contains('D') => match glob::Pattern::new(function) {
                Ok(pattern) => hooks.retain(|hook| !pattern.matches(hook)),
                Err(_) => return state.forget(&name),
            },
            true => hooks.retain(|hook| hook != function),
            false if !hooks.contains(function) => hooks.push(function.clone()),
            false => {}
        }
        if !flags.contains(['d', 'D']) && !state.functions.contains_key(function.as_str()) {
            state.define_opaque(function);
        }
        let value = match hooks.is_empty() && flags.contains(['d', 'D']) {
            true => Var::Unset,
            false => Var::Array(hooks),
        };
        state.set(&name, value);
    }

    // a directory change runs `chpwd` and the functions in `chpwd_functions`
    fn change_directory(&mut self, args: &[Word], cx: &Cx) {
        for name in ["PWD", "OLDPWD", "dirstack"] {
            self.touch(Touch::Define, (Namespace::Var, name.to_string()));
            self.progress.state.forget(name);
        }
        let arguments = Arguments::read(args, &self.progress.state, true);
        if arguments.flags().contains('q') && !arguments.unknown {
            return;
        }
        let quiet = arguments.unknown.then(|| self.progress.state.clone());
        self.change_hooks(cx);
        if let Some(quiet) = quiet {
            self.progress.state.merge(&quiet);
        }
    }

    fn change_hooks(&mut self, cx: &Cx) {
        let hooks = match self.progress.state.var("chpwd_functions") {
            Var::Array(hooks) => hooks,
            Var::Scalar(hook) => vec![hook],
            Var::Unset => Vec::new(),
            Var::Unknown => {
                self.lose("cd", Unknowable::Parameter("chpwd_functions".into()));
                return self.unknown_code();
            }
        };
        for hook in std::iter::once("chpwd".to_string()).chain(hooks) {
            match self.callable(&hook) {
                Some(body) => {
                    self.record_call(&hook);
                    self.call(&hook, &body, &[], cx);
                }
                None if self.progress.state.opaque(&hook, false) => self.unknown_code(),
                None => {}
            }
        }
    }

    // what `zstyle` leaves in the parameter when no style was set
    fn zstyle_lookup(&mut self, values: &[String]) {
        let state = &mut self.progress.state;
        let (name, style, empty) = match values {
            [option, _, style, name, ..] if option == "-s" => {
                (name, style, Var::Scalar(String::new()))
            }
            [option, _, style, name, ..] if option == "-b" => {
                (name, style, Var::Scalar("no".into()))
            }
            [option, _, style, name, ..] if option == "-a" => (name, style, Var::Array(Vec::new())),
            [option, name, _, style] if option == "-g" => (name, style, Var::Array(Vec::new())),
            [option, _, style, ..] if option == "-e" => return state.define_style(Some(style)),
            [option, ..] if option.starts_with('-') => return,
            [_, style, ..] => return state.define_style(Some(style)),
            _ => return,
        };
        if state.unset_style(style) {
            state.set(name, empty);
        }
    }

    fn set(&mut self, args: &[Word]) {
        let values = self.values(args);
        self.progress.state.options.command(Known::Set, &values);
        let mut values = values.into_iter();
        while let Some(value) = values.next() {
            let state = &mut self.progress.state;
            match value.as_deref() {
                None => {
                    state.set_positional(None);
                    state.forget_vars();
                    return;
                }
                Some("-o" | "+o") => {
                    values.next();
                }
                Some("-A" | "+A") => {
                    match values.next().flatten() {
                        Some(name) => state.forget(&name),
                        None => state.forget_vars(),
                    }
                    return;
                }
                Some(flags)
                    if flags.len() > 1 && flags != "--" && flags.starts_with(['-', '+']) => {}
                Some(_) => {
                    state.set_positional(None);
                    return;
                }
            }
        }
    }

    fn emulate(&mut self, args: &[Word], effects: &[(Touch, Key)]) {
        let values = self.values(args);
        self.progress.state.options.command(Known::Emulate, &values);
        if values.iter().any(|value| runs_command(value.as_deref())) {
            self.apply(effects);
        }
    }

    fn declare(&mut self, command: Known, args: &[Word], reserved: bool) {
        let arguments = Arguments::read(args, &self.progress.state, true);
        if arguments.unknown {
            self.record_assign(ANY, command == Known::Local);
            self.progress.state.forget_vars();
            if command != Known::Local {
                self.progress.state.forget_functions();
            }
            return;
        }
        let flags = arguments.flags();
        if flags.contains('f') {
            if flags.contains(['u', 'U']) {
                for operand in &arguments.operands {
                    match &operand.value {
                        Some(name) => self.progress.state.define_opaque(name),
                        None => self.progress.state.forget_functions(),
                    }
                }
            }
            return;
        }
        // outside every function `local` is `typeset`: there is no scope to be local to
        let global = arguments.switched('g') == Some(true) || command == Known::Export;
        let local = self.progress.state.in_function() && !global;
        if flags.contains('m') {
            self.record_assign(ANY, local);
            self.progress.state.forget_vars();
            return;
        }
        let array = flags.contains('a') || flags.contains('A');
        let attribute = attribute(command, &arguments);
        let exported = match command {
            Known::Export => Some(true),
            _ => arguments.switched('x'),
        };
        let tied = if flags.contains('T') { 2 } else { usize::MAX };
        let empty = match array {
            true => Var::Array(Vec::new()),
            false => Var::Scalar(String::new()),
        };
        for operand in arguments.words().take(tied) {
            let declared = match reserved {
                true => self.declared_operand(operand),
                false => self.declared_argument(operand),
            };
            let Some(Declared { name, value }) = declared else {
                self.record_assign(ANY, local);
                self.progress.state.forget_vars();
                continue;
            };
            let value = match value {
                Some(Var::Unknown) => Some(self.folded_operand(operand)),
                value => value,
            };
            let name = name.as_str();
            if let Some((base, _)) = name.split_once('[') {
                self.record_assign(base, local);
                self.progress.state.forget(base);
                continue;
            }
            let searched = match value {
                Some(Var::Unknown) => self.searched_operand(name, operand),
                _ => None,
            };
            match value {
                Some(value) => {
                    self.record_assign(name, local);
                    if local {
                        self.progress.state.declare_local(name);
                    }
                    match searched {
                        Some(search) => self.progress.state.set_search(name, search),
                        None => self.progress.state.set(name, value),
                    }
                }
                None if local => {
                    self.progress.state.declare_local(name);
                    self.progress.state.set(name, empty.clone());
                }
                None if flags.contains('p') => {}
                None => {
                    self.record_assign(name, local);
                    match self.progress.state.var(name) {
                        Var::Unset => self.progress.state.set(name, empty.clone()),
                        Var::Scalar(_) if array => self.progress.state.set(name, empty.clone()),
                        _ => {}
                    }
                }
            }
            if let Some(attribute) = attribute {
                self.progress.state.mark(name, attribute);
            }
            if let Some(exported) = exported {
                self.progress.state.export(name, exported);
                if !local {
                    self.record_export(name);
                }
            }
        }
    }

    // an operand of the builtin, not the reserved word: an argument like any other, which zsh
    // splits, globs and expands braces in. Known only where that and the assignment agree.
    fn declared_argument(&self, operand: &Word) -> Option<Declared> {
        let argument = expand::arg(operand, &self.progress.state)?;
        let declared = self.declared_operand(operand)?;
        let assigned = match &declared.value {
            Some(Var::Scalar(value)) => format!("{}={value}", declared.name),
            Some(_) => return None,
            None => declared.name.clone(),
        };
        (assigned == argument).then_some(declared)
    }

    fn declared_operand(&self, operand: &Word) -> Option<Declared> {
        let state = &self.progress.state;
        let literal = |word: &Word| {
            expand::arg(word, state).or_else(|| {
                let text = word.text();
                (!text.contains(['$', '`', '"', '\'', '\\'])).then(|| text.to_string())
            })
        };
        let (name, value) = match operand.split_at_equals() {
            Some((name, value)) => {
                let assigned = match value.text().starts_with('(') {
                    true => None,
                    false => expand::assigned(&value, state),
                };
                (
                    literal(&name)?,
                    Some(assigned.map_or(Var::Unknown, Var::Scalar)),
                )
            }
            None if operand.parts().is_none() => match operand.text().split_once('=') {
                Some((name, _)) => (literal(&script::word(name))?, Some(Var::Unknown)),
                None => (literal(operand)?, None),
            },
            None => {
                let text = expand::arg(operand, state)?;
                match text.split_once('=') {
                    Some((name, value)) => (name.to_string(), Some(Var::Scalar(value.to_string()))),
                    None => (text, None),
                }
            }
        };
        let base = name.split('[').next().unwrap_or_default();
        let plain = !base.is_empty()
            && !base.starts_with(|c: char| c.is_ascii_digit())
            && base.chars().all(|c| c == '_' || c.is_ascii_alphanumeric());
        plain.then_some(Declared { name, value })
    }

    fn folded_operand(&mut self, operand: &Word) -> Var {
        let value = operand.text().split_once('=').map(|(_, value)| value);
        let quoted = value.filter(|value| value.starts_with('"'));
        quoted
            .and_then(|value| self.folded_value(operand, value))
            .map_or(Var::Unknown, Var::Scalar)
    }

    // a value that is all one substitution of a `[fold].commands` command is its output
    fn folded_value(&mut self, word: &Word, value: &str) -> Option<String> {
        let [substitution] = word.expansions().substitutions.as_slice() else {
            return None;
        };
        let quoted = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'));
        let whole = quoted.unwrap_or(value);
        if substitution.in_param || substitution.range.len() != whole.len() {
            return None;
        }
        let inner = whole.strip_prefix("$(")?.strip_suffix(')')?;
        self.fold_output(inner)
    }

    fn assign(&mut self, assign: &Assign, local: bool) {
        let name = assign.name.text();
        let value = match &assign.value {
            Value::Scalar(value) => expand::assigned(value, &self.progress.state)
                .or_else(|| self.folded_value(value, value.text()))
                .map(Var::Scalar),
            Value::Array(values) => values
                .iter()
                .map(|value| expand::words(value, &self.progress.state))
                .collect::<Option<Vec<_>>>()
                .map(|values| Var::Array(values.concat())),
        };
        let shape = match (&value, &assign.value, assign.append) {
            (None, Value::Scalar(value), false) => self.shape_of(value),
            _ => None,
        };
        let causes: Option<Vec<String>> = match (&value, &assign.value) {
            (None, Value::Scalar(word)) => Some(unknown_parameters(word, &self.progress.state)),
            (None, Value::Array(words)) => Some(
                words
                    .iter()
                    .flat_map(|word| unknown_parameters(word, &self.progress.state))
                    .collect(),
            ),
            _ => None,
        };
        let next = match (value, assign.append) {
            (None, _) => Var::Unknown,
            (Some(value), false) => value,
            (Some(value), true) => append(self.progress.state.var(name), value),
        };
        let searched = match next {
            Var::Unknown => self.searched(name, &assign.value, assign.append),
            _ => None,
        };
        if local {
            self.progress.state.declare_local(name);
        }
        let touches = self.record_assignment(assign, local);
        self.apply(&touches);
        match (touches.first(), &next) {
            (Some((_, (Namespace::Function, function))), Var::Scalar(text)) if function != ANY => {
                self.define_text(function, text);
            }
            _ if !name.contains('[') => {
                match searched {
                    Some(search) => self.progress.state.set_search(name, search),
                    None => self.progress.state.set(name, next),
                }
                if let Some(shape) = shape {
                    self.progress.state.set_shape(name, shape);
                }
                if let Some(causes) = &causes {
                    self.progress.state.set_causes(name, causes);
                }
                self.take_snapshot(name, &assign.value);
            }
            _ => {}
        }
    }
}

struct Declared {
    name: String,
    value: Option<Var>,
}

fn attribute(command: Known, arguments: &Arguments) -> Option<Attribute> {
    let (added, removed) = (arguments.letters('-'), arguments.letters('+'));
    match () {
        () if matches!(command, Known::Integer | Known::Float) => Some(Attribute::Transformed),
        () if added.contains(['i', 'E', 'F', 'l', 'u', 'L', 'R', 'Z', 'A', 'T']) => {
            Some(Attribute::Transformed)
        }
        () if removed.contains('U') => Some(Attribute::Transformed),
        () if command == Known::Readonly || added.contains('r') => Some(Attribute::Readonly),
        () if added.contains('U') => Some(Attribute::Unique),
        () => None,
    }
}

// `typeset` and its like as zsh's reserved words, which read their operands as assignments
fn reserved(simple: &Simple) -> bool {
    simple
        .words
        .first()
        .and_then(|word| Known::parse(word.text()))
        .is_some_and(Known::declares)
}

pub(super) fn append(current: Var, value: Var) -> Var {
    match (current, value) {
        (Var::Unknown, _) | (_, Var::Unknown | Var::Unset) => Var::Unknown,
        (Var::Unset, value) => value,
        (Var::Scalar(current), Var::Scalar(value)) => Var::Scalar(current + &value),
        (Var::Array(mut current), Var::Array(value)) => {
            current.extend(value);
            Var::Array(current)
        }
        (Var::Array(mut current), Var::Scalar(value)) => {
            current.push(value);
            Var::Array(current)
        }
        (Var::Scalar(current), Var::Array(value)) => {
            let mut out = vec![current];
            out.extend(value);
            Var::Array(out)
        }
    }
}
