//! Commands whose output is fixed between builds, run once at build time.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use super::cache::{self, Cache, Key, Outcome};
use crate::eval::state::State;

pub(crate) struct Folder {
    allowed: Vec<Vec<String>>,
    timeout: Duration,
    runs: BTreeMap<Vec<String>, Outcome>,
    pub cache: Cache,
}

impl Folder {
    pub(crate) fn new(allowed: Vec<Vec<String>>, timeout: Duration, cache: Cache) -> Self {
        Self {
            allowed,
            timeout,
            runs: BTreeMap::new(),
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

    pub(crate) fn run(&mut self, argv: &[String], state: &State) -> Outcome {
        self.output(argv, state, self.allows(argv))
    }

    pub(crate) fn run_cached(&mut self, argv: &[String], state: &State) -> Outcome {
        self.output(argv, state, true)
    }

    fn output(&mut self, argv: &[String], state: &State, keep: bool) -> Outcome {
        if let Some(previous) = self.runs.get(argv) {
            return previous.clone();
        }
        let result = self.execute(argv, state, keep);
        self.runs.insert(argv.to_vec(), result.clone());
        result
    }

    fn execute(&mut self, argv: &[String], state: &State, keep: bool) -> Outcome {
        let program = match state.command(&argv[0]) {
            Some(Some(program)) => program,
            Some(None) => return Err(format!("{}: not found", argv[0])),
            None => return Err(format!("{}: search path unknown", argv[0])),
        };
        let path = state
            .path()
            .and_then(|path| std::env::join_paths(path).ok());
        let key = keep
            .then(|| Key::new(argv, &program, path.as_deref()))
            .flatten();
        let timeout = self.timeout;
        self.cache
            .get_or_run(key, || cache::run(argv, &program, path.as_deref(), timeout))
    }
}
