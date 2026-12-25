//! Wordcode compiled at build time by the zsh that runs the shell; zsh
//! ignores a `.zwc` made by another version, or one older than its source.

use std::ffi::OsStr;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use tempfile::TempPath;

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
    let written = || observe::read_to_string(source).unwrap_or_default();
    zcompile(zsh, &staging, source, env).map_err(|error| match error {
        Error::ZcompileFailed { stderr, .. } if unparsed(&stderr).is_some() => {
            unparsed_bundle(source, &written(), &stderr, true)
        }
        error => error,
    })?;
    newer_than(source, &staging, &wordcode)?;
    staging
        .persist(&wordcode)
        .map_err(|error| error.error)
        .context(Action::Write, &wordcode)
}

// zsh takes wordcode that is newer than its source
fn newer_than(source: &Path, staging: &Path, wordcode: &Path) -> Result<()> {
    let source_time = modified(source).ok_or_else(|| Error::NoMtime(source.to_path_buf()))?;
    #[expect(clippy::disallowed_methods, reason = "its own staging file")]
    let file = fs::File::open(staging).context(Action::Write, wordcode)?;
    if modified(staging).is_none_or(|time| time <= source_time) {
        file.set_modified(source_time + Duration::from_secs(1))
            .context(Action::Touch, wordcode)?;
    }
    file.sync_all().context(Action::Write, wordcode)
}

/// Wordcode for a bundle, compiled from its text before the bundle is
/// written and kept aside until it is.
pub(crate) struct Staged(TempPath);

/// Compiles `text`, the bundle that is to be `source`, beside it under
/// another name, so that text zsh cannot parse fails here before anything is
/// replaced. `None` when the text could not be put there or zsh made no
/// wordcode for another reason: the bundle is then compiled in place.
///
/// The name is as long as the bundle's and is all the wordcode holds of
/// where it came from, so with the bundle's name put in its place the
/// wordcode is the one zsh makes of the bundle itself.
pub(crate) fn stage(zsh: &Path, source: &Path, text: &str, env: &Vars) -> Result<Option<Staged>> {
    let Some((aside, name)) = aside(source, text) else {
        return Ok(None);
    };
    let Ok(compiled) = TempPath::try_from_path(path(&aside)) else {
        return Ok(None);
    };
    match zcompile(zsh, &compiled, &aside, env) {
        Ok(()) => {}
        Err(Error::ZcompileFailed { stderr, .. }) if unparsed(&stderr).is_some() => {
            return Err(unparsed_bundle(source, text, &stderr, false));
        }
        Err(_) => return Ok(None),
    }
    let bundle = source.file_name().and_then(OsStr::to_str);
    let renamed = bundle.is_some_and(|bundle| rename_within(&compiled, &name, bundle));
    Ok(renamed.then_some(Staged(compiled)))
}

impl Staged {
    /// Puts the wordcode beside `source`, which has been written since, as
    /// made now: zsh takes it for the bundle only while it is the newer.
    pub(crate) fn install(self, source: &Path) -> Result<()> {
        let wordcode = path(source);
        #[expect(clippy::disallowed_methods, reason = "its own staging file")]
        let file = fs::File::open(&self.0).context(Action::Write, &wordcode)?;
        file.set_modified(observe::now())
            .context(Action::Touch, &wordcode)?;
        newer_than(source, &self.0, &wordcode)?;
        self.0
            .persist(&wordcode)
            .map_err(|error| error.error)
            .context(Action::Write, &wordcode)
    }
}

// `text` written beside `source` under a hidden name of the same length that
// is nowhere in the text, and that name
fn aside(source: &Path, text: &str) -> Option<(TempPath, String)> {
    let bundle = source.file_name()?.to_str()?;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    if bundle.len() < SHORTEST || !bundle.chars().all(plain) {
        return None;
    }
    fs::create_dir_all(source.parent()?).ok()?;
    for attempt in 0..ATTEMPTS {
        let name = hidden(bundle.len(), attempt);
        if text.contains(&name) {
            continue;
        }
        let aside = source.with_file_name(&name);
        #[expect(clippy::disallowed_methods, reason = "opens a new file to write")]
        let created = fs::File::options()
            .write(true)
            .create_new(true)
            .open(&aside);
        match created {
            Ok(mut file) => {
                let aside = TempPath::try_from_path(aside).ok()?;
                let written = file
                    .write_all(text.as_bytes())
                    .and_then(|()| file.sync_all());
                return written.ok().map(|()| (aside, name));
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

// a name no shorter than this has room for letters enough to be no other file's
const SHORTEST: usize = 5;

const ATTEMPTS: u64 = 16;

// a dot and then letters and digits that differ from one call to the next
fn hidden(length: usize, attempt: u64) -> String {
    let random = RandomState::new();
    let digits = (0..length.saturating_sub(1)).map(|at| random.hash_one((attempt, at)) % 36);
    let letters = digits.filter_map(|digit| char::from_digit(u32::try_from(digit).ok()?, 36));
    std::iter::once('.').chain(letters).collect()
}

// the wordcode with each `from` in it turned into `to`, of the same length;
// whether there was one. zsh leaves wordcode read-only, so it is written anew.
fn rename_within(wordcode: &Path, from: &str, to: &str) -> bool {
    #[expect(clippy::disallowed_methods, reason = "its own staging file")]
    let made = fs::File::open(wordcode).and_then(|file| file.metadata());
    let (Ok(mut bytes), Ok(made)) = (observe::read(wordcode), made) else {
        return false;
    };
    let (from, to) = (from.as_bytes(), to.as_bytes());
    let places: Vec<usize> = bytes
        .windows(from.len())
        .enumerate()
        .filter_map(|(at, window)| (window == from).then_some(at))
        .collect();
    if from.len() != to.len() || places.is_empty() {
        return false;
    }
    for place in places {
        bytes[place..place + to.len()].copy_from_slice(to);
    }
    let written = fs::remove_file(wordcode)
        .and_then(|()| fs::write(wordcode, bytes))
        .and_then(|()| fs::set_permissions(wordcode, made.permissions()));
    written.is_ok()
}

// the line zsh stopped at, and what it said of it
fn unparsed(stderr: &str) -> Option<(usize, &str)> {
    let (place, message) = stderr.split_once(": parse error")?;
    let line = place.rsplit(':').next()?.parse().ok()?;
    Some((line, message.trim()))
}

fn unparsed_bundle(source: &Path, text: &str, stderr: &str, written: bool) -> Error {
    let (line, near) = unparsed(stderr).unwrap_or_default();
    let statement = text.lines().nth(line.saturating_sub(1)).unwrap_or_default();
    Error::BundleUnparsed {
        path: source.to_path_buf(),
        line,
        near: near.to_string(),
        statement: statement.trim().chars().take(SHOWN).collect(),
        written,
    }
}

// the most of a line an error shows
const SHOWN: usize = 160;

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
