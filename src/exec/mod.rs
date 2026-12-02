pub(crate) mod cache;
pub(crate) mod fold;
pub(crate) mod git;
pub(crate) mod probe;
pub(crate) mod process;
pub(crate) mod shell;

use std::path::Path;

use crate::diag::{Action, Error, IoContext, Result};

pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| Error::NoParent(path.to_path_buf()))?;
    std::fs::create_dir_all(directory).context(Action::Create, directory)?;
    let staging = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&staging, text).context(Action::Write, &staging)?;
    std::fs::rename(&staging, path)
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&staging);
        })
        .context(Action::Write, path)
}
