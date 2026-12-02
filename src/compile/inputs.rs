use std::path::{Path, PathBuf};

use super::defer::Deferral;

pub(super) struct Inputs {
    root: PathBuf,
    zsh: Option<PathBuf>,
    path_helper_root: String,
    build_path: Vec<PathBuf>,
    deferral: Deferral,
}

impl Inputs {
    pub(super) fn new(
        root: PathBuf,
        zsh: Option<PathBuf>,
        path_helper_root: String,
        build_path: Vec<PathBuf>,
        deferral: Deferral,
    ) -> Self {
        Self {
            root,
            zsh,
            path_helper_root,
            build_path,
            deferral,
        }
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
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
}
