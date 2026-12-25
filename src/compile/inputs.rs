use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::defer::Deferral;
use crate::eval::expand::{Env, Var};
use crate::eval::options::Opt;
use crate::eval::state::State;
use crate::exec::git;
use crate::syntax::Word;

pub(super) struct Inputs {
    ownership: Ownership,
    zsh: Option<PathBuf>,
    path_helper_root: String,
    build_path: Vec<PathBuf>,
    deferral: Deferral,
    helpers: Option<PathBuf>,
    fallback: BTreeMap<String, Option<String>>,
}

struct Fallback<'a> {
    state: &'a State,
    values: &'a BTreeMap<String, Option<String>>,
}

impl Env for Fallback<'_> {
    fn var(&self, name: &str) -> Var {
        match (self.state.var(name), self.values.get(name)) {
            (Var::Unknown, Some(value)) => value.clone().map_or(Var::Unset, Var::Scalar),
            (known, _) => known,
        }
    }

    fn option(&self, option: Opt) -> Option<bool> {
        self.state.option(option)
    }
}

impl Inputs {
    pub(super) fn new(
        ownership: Ownership,
        zsh: Option<PathBuf>,
        path_helper_root: String,
        build_path: Vec<PathBuf>,
        deferral: Deferral,
        helpers: Option<PathBuf>,
        fallback: BTreeMap<String, Option<String>>,
    ) -> Self {
        Self {
            ownership,
            zsh,
            path_helper_root,
            build_path,
            deferral,
            helpers,
            fallback,
        }
    }

    pub(super) fn resolve(
        &self,
        word: &Word,
        state: &State,
        evaluate: fn(&Word, &dyn Env) -> Option<String>,
    ) -> Option<String> {
        let values = &self.fallback;
        evaluate(word, &Fallback { state, values })
    }

    pub(super) fn owns(&mut self, path: &Path) -> bool {
        self.ownership.owns(path)
    }

    pub(super) fn zsh(&self) -> Option<&Path> {
        self.zsh.as_deref()
    }

    pub(super) fn path_helper_root(&self) -> &str {
        &self.path_helper_root
    }

    pub(super) fn build_path(&self) -> &[PathBuf] {
        &self.build_path
    }

    pub(super) fn deferral(&self) -> &Deferral {
        &self.deferral
    }

    pub(super) fn ships(&self, path: &Path) -> bool {
        self.helpers.as_deref() == Some(path)
    }

    pub(super) fn helpers(&self) -> Option<&Path> {
        self.helpers.as_deref()
    }
}

pub(crate) struct Ownership {
    checkouts: BTreeSet<PathBuf>,
    dirs: Vec<PathBuf>,
    known: HashMap<PathBuf, bool>,
}

impl Ownership {
    pub(crate) fn new(config_dir: Option<&Path>, files: &[PathBuf]) -> Self {
        let files: Vec<PathBuf> = files
            .iter()
            .flat_map(|file| {
                [
                    Some(file.clone()),
                    crate::exec::observe::canonicalize(file).ok(),
                ]
            })
            .flatten()
            .collect();
        Self {
            checkouts: files.iter().filter_map(|file| git::dir(file)).collect(),
            dirs: config_dir
                .into_iter()
                .chain(files.iter().filter_map(|file| file.parent()))
                .map(Path::to_path_buf)
                .collect(),
            known: HashMap::new(),
        }
    }

    fn owns(&mut self, path: &Path) -> bool {
        if let Some(own) = self.known.get(path) {
            return *own;
        }
        let own = match git::dir(path) {
            Some(checkout) => self.checkouts.contains(&checkout),
            None => self.dirs.iter().any(|dir| path.starts_with(dir)),
        };
        self.known.insert(path.to_path_buf(), own);
        own
    }
}
