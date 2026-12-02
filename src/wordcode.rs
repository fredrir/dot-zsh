//! Wordcode compiled at build time by the zsh that runs the shell; zsh
//! ignores a `.zwc` made by another version, or one older than its source.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::process::output;

use crate::cache::{self, Cache, Key};
use crate::script;
use crate::state::State;

const TIMEOUT: Duration = Duration::from_secs(60);

const SAME_CODE: &str = "eval \"__dz_left() {\n$1\n}\" && eval \"__dz_right() {\n$2\n}\" && \
[[ $functions[__dz_left] == \"$functions[__dz_right]\" ]] && print same";

const SAME_EXPANSION: &str = "eval \"$1\" && eval \"__dz_left() {\n$2\n}\" && setopt no_aliases && \
eval \"__dz_right() {\n$3\n}\" && [[ $functions[__dz_left] == \"$functions[__dz_right]\" ]] || exit\n\
unalias -m '*' 2>/dev/null; unalias -s -m '*' 2>/dev/null; setopt aliases\n\
eval \"$4\" && eval \"__dz_text() {\n$5\n}\" && setopt no_aliases && \
eval \"__dz_code() {\n$5\n}\" && [[ $functions[__dz_text] == \"$functions[__dz_code]\" ]] && print same";

pub struct Expansion<'a> {
    pub aliases: &'a str,
    pub original: &'a str,
    pub expanded: &'a str,
    pub seen: &'a str,
    pub protected: &'a str,
}

pub fn same_expansion(zsh: &Path, expansion: &Expansion, cache: &mut Cache) -> bool {
    let program = zsh.to_string_lossy().into_owned();
    let parts = [
        expansion.aliases,
        expansion.original,
        expansion.expanded,
        expansion.seen,
        expansion.protected,
    ];
    let identity: Vec<String> = [program.clone(), "alias-expansion".to_string()]
        .into_iter()
        .chain(
            parts
                .iter()
                .map(|part| format!("{:016x}", script::hash(part))),
        )
        .collect();
    let argv: Vec<String> = [
        program,
        "-fc".to_string(),
        SAME_EXPANSION.to_string(),
        "zsh".to_string(),
    ]
    .into_iter()
    .chain(parts.iter().map(|part| part.to_string()))
    .collect();
    cache
        .get_or_run(Key::new(&identity, zsh, None), || {
            cache::run(&argv, zsh, None, TIMEOUT)
        })
        .is_ok_and(|output| output.trim() == "same")
}

pub fn shell(search: &State) -> Option<PathBuf> {
    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|shell| {
            shell
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("zsh"))
        })
        .and_then(|shell| search.command(&shell.to_string_lossy()).flatten())
        .or_else(|| search.command("zsh").flatten())
}

pub fn shell_version(zsh: &Path, cache: &mut Cache) -> Result<String, String> {
    let argv = [
        zsh.to_string_lossy().into_owned(),
        "-fc".to_string(),
        "print -r -- $ZSH_VERSION".to_string(),
    ];
    let output = cache.get_or_run(Key::new(&argv, zsh, None), || {
        cache::run(&argv, zsh, None, TIMEOUT)
    })?;
    match output.trim() {
        "" => Err(format!("{}: version unknown", zsh.display())),
        version => Ok(version.to_string()),
    }
}

pub fn same_code(zsh: &Path, left: &str, right: &str, cache: &mut Cache) -> bool {
    let program = zsh.to_string_lossy().into_owned();
    let identity = [
        program.clone(),
        "same-code".to_string(),
        format!("{:016x}", script::hash(left)),
        format!("{:016x}", script::hash(right)),
    ];
    let argv = [
        program,
        "-fc".to_string(),
        SAME_CODE.to_string(),
        "zsh".to_string(),
        left.to_string(),
        right.to_string(),
    ];
    cache
        .get_or_run(Key::new(&identity, zsh, None), || {
            cache::run(&argv, zsh, None, TIMEOUT)
        })
        .is_ok_and(|output| output.trim() == "same")
}

pub fn path(source: &Path) -> PathBuf {
    PathBuf::from(format!("{}.zwc", source.display()))
}

pub fn version(wordcode: &Path) -> Option<String> {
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

pub fn current(source: &Path, wordcode: &Path, version: &str) -> bool {
    let newer = match (modified(wordcode), modified(source)) {
        (Some(wordcode), Some(source)) => wordcode > source,
        _ => false,
    };
    newer && self::version(wordcode).as_deref() == Some(version)
}

pub fn compile(zsh: &Path, source: &Path) -> Result<(), String> {
    let wordcode = path(source);
    let staging = PathBuf::from(format!("{}.{}.zwc", source.display(), std::process::id()));
    let result = zcompile(zsh, &staging, source).and_then(|()| {
        let source_time =
            modified(source).ok_or_else(|| format!("{}: no mtime", source.display()))?;
        if modified(&staging).is_none_or(|time| time <= source_time) {
            fs::File::open(&staging)
                .and_then(|file| file.set_modified(source_time + Duration::from_secs(1)))
                .map_err(|error| format!("touch {}: {error}", staging.display()))?;
        }
        fs::rename(&staging, &wordcode)
            .map_err(|error| format!("write {}: {error}", wordcode.display()))
    });
    if result.is_err() {
        let _ = fs::remove_file(&staging);
    }
    result
}

fn zcompile(zsh: &Path, staging: &Path, source: &Path) -> Result<(), String> {
    let mut command = Command::new(zsh);
    command
        .args(["-fc", "zcompile -U -- \"$1\" \"$2\"", "zsh"])
        .arg(staging)
        .arg(source)
        .stdin(Stdio::null());
    let captured = output(&mut command, TIMEOUT)
        .map_err(|error| format!("zcompile {}: {error}", source.display()))?;
    if captured.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&captured.stderr);
    let reason = stderr.lines().next().unwrap_or_default();
    Err(format!(
        "zcompile {}: {}",
        source.display(),
        if reason.is_empty() {
            captured.status.to_string()
        } else {
            reason.to_string()
        }
    ))
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

#[cfg(test)]
#[path = "../tests/unit/wordcode_tests.rs"]
mod tests;
