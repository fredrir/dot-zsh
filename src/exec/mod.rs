pub(crate) mod cache;
pub(crate) mod env;
pub(crate) mod fold;
pub(crate) mod git;
pub(crate) mod probe;
pub(crate) mod process;
pub(crate) mod shell;

use std::path::Path;

use crate::diag::{Action, Error, IoContext, Result};

pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(Error::NoParent(path.to_path_buf()));
    };
    std::fs::create_dir_all(directory).context(Action::Create, directory)?;
    let staging = directory.join(format!(".{}.{}.tmp", name.display(), std::process::id()));
    let written = std::fs::write(&staging, text)
        .context(Action::Write, &staging)
        .and_then(|()| std::fs::rename(&staging, path).context(Action::Write, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    written
}

#[cfg(test)]
#[path = "../../tests/unit/exec/mod_tests.rs"]
mod tests;
