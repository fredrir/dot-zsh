pub(crate) mod ahead;
pub(crate) mod cache;
pub(crate) mod env;
pub(crate) mod filenames;
pub(crate) mod fold;
pub(crate) mod git;
pub(crate) mod observe;
pub(crate) mod probe;
pub(crate) mod process;
mod session;
pub(crate) mod shell;

use std::ffi::OsString;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use tempfile::NamedTempFile;

use crate::diag::{Action, Error, IoContext, Result};

pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let mut staged = staging(path, ".tmp")?;
    staged
        .as_file_mut()
        .write_all(text.as_bytes())
        .and_then(|()| staged.as_file().sync_all())
        .context(Action::Write, path)?;
    staged
        .persist(path)
        .map_err(|error| error.error)
        .context(Action::Write, path)?;
    Ok(())
}

#[expect(clippy::disallowed_methods, reason = "opens a new file to write")]
pub(crate) fn staging(path: &Path, suffix: &str) -> Result<NamedTempFile> {
    let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(Error::NoParent(path.to_path_buf()));
    };
    std::fs::create_dir_all(directory).context(Action::Create, directory)?;
    let mut prefix = OsString::from(".");
    prefix.push(name);
    prefix.push(".");
    tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(suffix)
        .make_in(directory, |staging| {
            File::options().write(true).create_new(true).open(staging)
        })
        .context(Action::Write, path)
}

#[cfg(test)]
#[path = "../../tests/unit/exec/mod_tests.rs"]
mod tests;
