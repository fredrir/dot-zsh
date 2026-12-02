//! The global startup files zsh reads before `.zshrc`, and the user's
//! `.zprofile`, compiled to run from the bundle in zsh's order.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::scope::Scope;
use super::statements::placeholder;
use super::{Compiler, Cx, Mode, Origin};
use crate::diag::{Declined, Result};
use crate::eval::alias::{Seen, Table};
use crate::eval::state::State;

pub(crate) const FLAG: &str = "_dot_zsh_rcs";

const LOGIN: &str = "zprofile";
const INTERACTIVE: &str = "zshrc";
const ENV: &str = "zshenv";

pub(crate) struct Startup<'a> {
    pub dir: &'a Path,
    pub link: PathBuf,
    pub profile: Option<PathBuf>,
    pub env: &'a [PathBuf],
}

pub(crate) enum Outcome {
    Compiled(Section),
    Empty,
    Kept {
        path: Option<PathBuf>,
        reason: Declined,
        fixable: bool,
    },
}

pub(crate) struct Section {
    pub text: String,
    pub sources: Vec<PathBuf>,
    pub profile: Option<PathBuf>,
}

pub(crate) struct AliasChange {
    before: (Table, BTreeSet<String>),
    after: (Table, BTreeSet<String>),
}

impl AliasChange {
    fn new(before: &State, after: &State) -> Self {
        let aliases = |state: &State| (state.alias_table.clone(), state.aliases.clone());
        Self {
            before: aliases(before),
            after: aliases(after),
        }
    }

    pub(crate) fn apply(&self, state: &mut State) {
        state.alias_table.apply(&self.before.0, &self.after.0);
        for name in self.before.1.difference(&self.after.1) {
            state.aliases.remove(name);
        }
        state
            .aliases
            .extend(self.after.1.difference(&self.before.1).cloned());
    }
}

pub(crate) struct StartupAliases {
    pub zshenv: AliasChange,
    pub rcs: AliasChange,
}

impl Compiler {
    pub(crate) fn system(&mut self, state: State, startup: &Startup) -> Result<Outcome> {
        let saved = std::mem::replace(&mut self.progress.state, state);
        let mark = self.progress.mark();
        self.progress.state.forget("PATH");
        let mut result = Ok(());
        for env in startup.env {
            result = result.and(self.analyze(env));
        }
        self.sticky.refusals.clear();
        let dependencies = self.sticky.dependencies.len();
        let outcome = result.map(|()| self.section(startup));
        let outcome = match outcome {
            Ok(Outcome::Compiled(mut section)) => {
                section
                    .sources
                    .extend(self.sticky.dependencies.drain(dependencies..));
                Ok(Outcome::Compiled(section))
            }
            other => {
                self.progress.rewind(mark);
                self.sticky.dependencies.truncate(dependencies);
                other
            }
        };
        self.progress.state = saved;
        outcome
    }

    pub(crate) fn startup_aliases(&mut self, state: State, startup: &Startup) -> StartupAliases {
        let saved = std::mem::replace(&mut self.progress.state, state);
        let mark = self.progress.mark();
        let dependencies = self.sticky.dependencies.len();
        let emulation_changed = self.sticky.emulation_changed;
        self.progress.state.forget("PATH");
        let start = self.progress.state.clone();
        self.analyze_startup(&startup.dir.join(ENV));
        let zshenv = AliasChange::new(&start, &self.progress.state);
        for env in startup.env {
            if self.analyze(env).is_err() {
                self.progress.state.alias_table.forget_all();
            }
        }
        let before = self.progress.state.clone();
        let login: Vec<PathBuf> = [startup.dir.join(LOGIN), startup.link.clone()]
            .into_iter()
            .filter(|path| path.exists())
            .collect();
        if !login.is_empty() {
            for path in &login {
                self.analyze_startup(path);
            }
            self.progress.state.merge(&before);
        }
        self.analyze_startup(&startup.dir.join(INTERACTIVE));
        let rcs = AliasChange::new(&before, &self.progress.state);
        let mut seen = Seen::from_table(&before.alias_table);
        seen.extend(Seen::from_table(&self.progress.state.alias_table));
        self.progress.rewind(mark);
        self.sticky.dependencies.truncate(dependencies);
        self.sticky.emulation_changed = emulation_changed;
        self.progress.state = saved;
        self.sticky.alias_seen.extend(seen);
        StartupAliases { zshenv, rcs }
    }

    fn analyze_startup(&mut self, path: &Path) {
        if !path.exists() {
            return;
        }
        let Ok(script) = super::read_script(path) else {
            self.progress.state.alias_table.forget_all();
            return;
        };
        let parse = Table::default();
        let cx = Cx {
            mode: Mode::Startup,
            origin: Some(path),
            analysis: true,
            ..Cx::top(&parse)
        };
        let file = cx.open_file(path);
        let result = self.compile(&script, &cx.in_file(&file), false);
        if result.is_err() {
            self.progress.state.alias_table.forget_all();
        }
    }

    fn section(&mut self, startup: &Startup) -> Outcome {
        let global = |name: &str| {
            let path = startup.dir.join(name);
            path.exists().then_some(path)
        };
        let login = global(LOGIN);
        let interactive = global(INTERACTIVE);
        let profile = match (startup.link.exists(), &startup.profile) {
            (false, _) => None,
            (true, Some(profile)) if same_file(&startup.link, profile) => Some(profile.clone()),
            (true, _) => {
                return Outcome::Kept {
                    path: None,
                    reason: Declined::NotLinked {
                        link: startup.link.clone(),
                        profile: startup.profile.clone(),
                    },
                    fixable: true,
                };
            }
        };
        if login.is_none() && interactive.is_none() && profile.is_none() {
            return Outcome::Empty;
        }
        let mut login_text = String::new();
        let before_login = (
            self.progress.state.alias_table.clone(),
            self.progress.state.aliases.clone(),
        );
        for path in login.iter().chain(profile.as_ref().map(|_| &startup.link)) {
            match self.startup_file(path) {
                Ok(text) => login_text.push_str(&text),
                Err(reason) => return kept(path, reason, *path == startup.link),
            }
        }
        self.progress.state.alias_table.merge(&before_login.0);
        self.progress
            .state
            .aliases
            .retain(|name| before_login.1.contains(name));
        let mut interactive_text = String::new();
        if let Some(path) = &interactive {
            match self.startup_file(path) {
                Ok(text) => interactive_text.push_str(&text),
                Err(reason) => return kept(path, reason, false),
            }
        }
        let login_block = if login.is_some() || profile.is_some() {
            format!("if [[ -o login ]]; then\n{}fi\n", placeholder(login_text))
        } else {
            String::new()
        };
        let text = format!(
            "if (( ${{+{FLAG}}} )); then\nunset {FLAG}\nsetopt global_rcs\n{login_block}{interactive_text}fi\n"
        );
        if let Err(error) = crate::syntax::script::parse(&text) {
            return kept(startup.dir, Declined::Section(error), false);
        }
        let mut sources = vec![startup.dir.to_path_buf()];
        sources.extend(login.into_iter().chain(interactive));
        sources.extend(profile.clone());
        Outcome::Compiled(Section {
            text,
            sources,
            profile,
        })
    }

    fn startup_file(&mut self, path: &Path) -> Result<String, Declined> {
        let script = super::read_script(path)?;
        let parse = Table::default();
        let cx = Cx {
            mode: Mode::Startup,
            origin: Some(path),
            source: path.to_str().map(Origin::File),
            scope: Scope {
                startup: true,
                ..Scope::default()
            },
            ..Cx::top(&parse)
        };
        let file = cx.open_file(path);
        let text = self.compile(&script, &cx.in_file(&file), false);
        match std::mem::take(&mut self.sticky.refusals).into_iter().next() {
            Some(reason) => Err(reason),
            None => text,
        }
    }
}

fn kept(path: &Path, reason: Declined, fixable: bool) -> Outcome {
    Outcome::Kept {
        path: Some(path.to_path_buf()),
        reason,
        fixable,
    }
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}
