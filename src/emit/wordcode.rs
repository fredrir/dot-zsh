//! Wordcode compiled at build time by the zsh that runs the shell; zsh
//! ignores a `.zwc` made by another version, or one older than its source.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::diag::{Action, Error, IoContext, Result};
use crate::exec;
use crate::exec::env::Vars;
use crate::exec::observe;
use crate::exec::probe::TIMEOUT;
use crate::exec::process::output;

pub(crate) fn path(source: &Path) -> PathBuf {
    PathBuf::from(format!("{}.zwc", source.display()))
}

fn version(wordcode: &Path) -> Option<String> {
    let header = observe::head(wordcode, 64)?;
    if !(header.starts_with(&[7, 6, 5, 4]) || header.starts_with(&[4, 5, 6, 7])) {
        return None;
    }
    let version = header.get(8..)?;
    let end = version.iter().position(|byte| *byte == 0)?;
    String::from_utf8(version[..end].to_vec()).ok()
}

pub(crate) fn current(source: &Path, wordcode: &Path, version: &str) -> bool {
    let newer = match (modified(wordcode), modified(source)) {
        (Some(wordcode), Some(source)) => wordcode > source,
        _ => false,
    };
    newer && self::version(wordcode).as_deref() == Some(version)
}

pub(crate) fn compile(zsh: &Path, source: &Path, env: &Vars) -> Result<()> {
    let wordcode = path(source);
    let staging = exec::staging(&wordcode, ".zwc")?.into_temp_path();
    zcompile(zsh, &staging, source, env)?;
    let source_time = modified(source).ok_or_else(|| Error::NoMtime(source.to_path_buf()))?;
    #[expect(clippy::disallowed_methods, reason = "its own staging file")]
    let file = fs::File::open(&staging).context(Action::Write, &wordcode)?;
    if modified(&staging).is_none_or(|time| time <= source_time) {
        file.set_modified(source_time + Duration::from_secs(1))
            .context(Action::Touch, &wordcode)?;
    }
    file.sync_all().context(Action::Write, &wordcode)?;
    staging
        .persist(&wordcode)
        .map_err(|error| error.error)
        .context(Action::Write, &wordcode)
}

fn zcompile(zsh: &Path, staging: &Path, source: &Path, env: &Vars) -> Result<()> {
    let mut command = Command::new(zsh);
    command
        .args(["-fc", "zcompile -U -- \"$1\" \"$2\"", "zsh"])
        .arg(staging)
        .arg(source)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null());
    let captured = output(&mut command, TIMEOUT).map_err(|error| Error::Zcompile {
        path: source.to_path_buf(),
        source: error,
    })?;
    if captured.status.success() {
        return Ok(());
    }
    let path = source.to_path_buf();
    let stderr = String::from_utf8_lossy(&captured.stderr);
    Err(match stderr.lines().next().unwrap_or_default() {
        "" => Error::ZcompileExited {
            path,
            status: captured.status,
        },
        line => Error::ZcompileFailed {
            path,
            stderr: line.to_string(),
        },
    })
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    observe::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

#[cfg(test)]
#[path = "../../tests/unit/emit/wordcode_tests.rs"]
mod tests;
