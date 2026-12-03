//! Wordcode compiled at build time by the zsh that runs the shell; zsh
//! ignores a `.zwc` made by another version, or one older than its source.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::diag::{Action, Error, IoContext, Result};
use crate::exec::env::Vars;
use crate::exec::probe::TIMEOUT;
use crate::exec::process::output;

pub(crate) fn path(source: &Path) -> PathBuf {
    PathBuf::from(format!("{}.zwc", source.display()))
}

fn version(wordcode: &Path) -> Option<String> {
    let mut header = Vec::new();
    fs::File::open(wordcode)
        .ok()?
        .take(64)
        .read_to_end(&mut header)
        .ok()?;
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
    let staging = PathBuf::from(format!("{}.{}.zwc", source.display(), std::process::id()));
    let result = zcompile(zsh, &staging, source, env).and_then(|()| {
        let source_time = modified(source).ok_or_else(|| Error::NoMtime(source.to_path_buf()))?;
        if modified(&staging).is_none_or(|time| time <= source_time) {
            fs::File::open(&staging)
                .and_then(|file| file.set_modified(source_time + Duration::from_secs(1)))
                .context(Action::Touch, &staging)?;
        }
        fs::rename(&staging, &wordcode).context(Action::Write, &wordcode)
    });
    if result.is_err() {
        let _ = fs::remove_file(&staging);
    }
    result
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
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

#[cfg(test)]
#[path = "../../tests/unit/emit/wordcode_tests.rs"]
mod tests;
