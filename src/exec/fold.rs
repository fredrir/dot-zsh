//! Commands whose output is fixed between builds, run once at build time.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use super::cache::{self, Cache, Key, Outcome, Unkept};
use super::env::{Inherited, Vars};
use super::observe;
use crate::diag::Result;
use crate::eval::state::State;

const FORM: &str = "output-form";

pub(crate) struct Folder {
    allowed: Vec<Vec<String>>,
    timeout: Duration,
    runs: BTreeMap<(Vec<String>, Vars), (Outcome, bool)>,
    pub inherited: Inherited,
    pub cache: Cache,
}

impl Folder {
    pub(crate) fn new(
        allowed: Vec<Vec<String>>,
        timeout: Duration,
        cache: Cache,
        inherited: Inherited,
    ) -> Self {
        Self {
            allowed,
            timeout,
            runs: BTreeMap::new(),
            inherited,
            cache,
        }
    }

    fn allows(&self, argv: &[String]) -> bool {
        let Some((program, args)) = argv.split_first() else {
            return false;
        };
        let name = Path::new(program)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.allowed
            .iter()
            .any(|allowed| allowed[0] == name && allowed[1..] == *args)
    }

    pub(crate) fn applies(&self, argv: &[String], state: &State) -> bool {
        self.allows(argv) && matches!(state.command(&argv[0]), Some(Some(_)))
    }

    pub(crate) fn run(&mut self, argv: &[String], state: &State) -> Result<Outcome> {
        self.output(argv, state, self.allows(argv))
    }

    pub(crate) fn run_cached(&mut self, argv: &[String], state: &State) -> Result<Outcome> {
        self.output(argv, state, true)
    }

    /// Whether the command prints what `form` accepts. A yes is kept as the
    /// command's output would be; a no is asked again by the next build.
    pub(crate) fn prints(
        &mut self,
        argv: &[String],
        state: &State,
        form: fn(&str) -> bool,
    ) -> bool {
        let Some(Some(program)) = state.command(&argv[0]) else {
            return false;
        };
        let identity: Vec<String> = [FORM.to_string()]
            .into_iter()
            .chain(argv.iter().cloned())
            .collect();
        let key = Key::new(&identity, &program, &self.inherited.command(state));
        if key.as_ref().is_some_and(|key| self.cache.confirmed(key)) {
            return true;
        }
        let printed =
            observe::aside(|| matches!(self.run(argv, state), Ok(Ok(output)) if form(&output)));
        match (printed, key) {
            (true, Some(key)) => self.cache.confirm(key),
            _ => observe::volatile(),
        }
        printed
    }

    fn output(&mut self, argv: &[String], state: &State, keep: bool) -> Result<Outcome> {
        let env = self.inherited.command(state);
        let run = (argv.to_vec(), env);
        let ran = self.runs.get(&run).filter(|(_, kept)| *kept || !keep);
        if let Some((previous, _)) = ran {
            return Ok(previous.clone());
        }
        let result = self.execute(argv, state, &run.1, keep)?;
        self.runs.insert(run, (result.clone(), keep));
        Ok(result)
    }

    fn execute(
        &mut self,
        argv: &[String],
        state: &State,
        env: &Vars,
        keep: bool,
    ) -> Result<Outcome> {
        let program = match state.command(&argv[0]) {
            Some(Some(program)) => program,
            Some(None) => return Ok(Err(format!("{}: not found", argv[0]))),
            None => return Ok(Err(format!("{}: search path unknown", argv[0]))),
        };
        let timeout = self.timeout;
        let run = || cache::run(argv, &program, env, timeout);
        match keep.then(|| Key::new(argv, &program, env)).flatten() {
            Some(key) => self.cache.get_or_run(Some(key), run),
            None => {
                let command = Unkept::new(argv, &program, env, keep);
                self.cache.run_unkept(command, run)
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/fold_tests.rs"]
mod tests;
