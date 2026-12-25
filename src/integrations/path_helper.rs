//! Native zsh for system commands whose output depends on the runtime
//! environment: their fixed inputs are read now, the rest is left to run.

use crate::exec::observe::{self, FileType};
use std::cmp::Ordering;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::program;
use crate::diag::Declined;
use crate::syntax::quote;

pub(crate) fn emulates(argv: &[String]) -> bool {
    program(argv) == Some("path_helper") && argv[1..] == ["-s"]
}

#[derive(Debug, PartialEq, Eq)]
pub struct PathHelper {
    path: Vec<String>,
    manpath: Vec<String>,
    pub(crate) sources: Vec<PathBuf>,
}

impl PathHelper {
    pub fn load(root: &str) -> Result<Self, Declined> {
        let mut sources = vec![PathBuf::from(format!("{root}/etc"))];
        let path = entries(root, "/etc/paths", "/etc/paths.d", &mut sources)?;
        let manpath = entries(root, "/etc/manpaths", "/etc/manpaths.d", &mut sources)?;
        Ok(Self {
            path,
            manpath,
            sources,
        })
    }

    pub fn code(&self, original: &str) -> String {
        let original = original.trim_end_matches('\n');
        format!(
            r#"if [[ -n ${{PATH_HELPER_ROOT+1}} || $IFS != $' \t\n\0' || ${{(t)PATH}} != *export* || $PATH$MANPATH == *[\"\$\\\`$'\t\n']* || $PATH$MANPATH == *'  '* ]]; then
{original}
else
() {{
local -a entries=({path})
local entry
for entry in "${{(@s.:.)PATH}}"; do
[[ -n $entry && ${{entries[(Ie)$entry]}} == 0 ]] && entries+=("$entry")
done
PATH=${{(j.:.)entries}}
export PATH
[[ ${{(t)MANPATH}} == *export* ]] || return 0
entries=({manpath})
for entry in "${{(@s.:.)MANPATH}}"; do
[[ -n $entry && ${{entries[(Ie)$entry]}} == 0 ]] && entries+=("$entry")
done
MANPATH=${{(j.:.)entries}}:
export MANPATH
}}
fi
"#,
            path = words(&self.path),
            manpath = words(&self.manpath),
        )
    }
}

fn words(values: &[String]) -> String {
    values
        .iter()
        .map(|value| quote::word(value))
        .collect::<Vec<_>>()
        .join(" ")
}

fn entries(
    root: &str,
    defaults: &str,
    directory: &str,
    sources: &mut Vec<PathBuf>,
) -> Result<Vec<String>, Declined> {
    let defaults = PathBuf::from(format!("{root}{defaults}"));
    let directory = PathBuf::from(format!("{root}{directory}"));
    sources.push(defaults.clone());
    sources.push(directory.clone());
    let mut files = Vec::new();
    match file_type(&defaults)? {
        Some(kind) if kind.is_file() => files.push(defaults.clone()),
        Some(kind) if kind.is_dir() => return Err(Declined::Directory(defaults)),
        _ => {}
    }
    if file_type(&directory)?.is_some_and(|kind| kind.is_dir()) {
        let unreadable = |source| Declined::Unreadable {
            path: directory.clone(),
            source,
        };
        let unsupported = |name| Declined::UnsupportedName {
            dir: directory.clone(),
            name,
        };
        let mut names = Vec::new();
        for entry in observe::read_dir(&directory).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            names.push(entry.file_name().into_string().map_err(unsupported)?);
        }
        sort_names(&mut names).map_err(|name| Declined::UnsortableName(directory.join(name)))?;
        for name in names {
            let file = directory.join(name);
            if file_type(&file)?.is_some_and(|kind| kind.is_file()) {
                sources.push(file.clone());
                files.push(file);
            }
        }
    }
    let mut out: Vec<String> = Vec::new();
    for file in files {
        let bytes = observe::read(&file).map_err(|source| Declined::Unreadable {
            path: file.clone(),
            source,
        })?;
        for line in bytes.split(|byte| *byte == b'\n') {
            if line.is_empty() {
                continue;
            }
            let entry = std::str::from_utf8(line)
                .ok()
                .filter(|entry| entry.bytes().all(quote::is_plain) && !entry.contains(':'))
                .ok_or_else(|| Declined::UnsupportedEntry(file.clone()))?;
            if !out.iter().any(|known| known == entry) {
                out.push(entry.to_string());
            }
        }
    }
    Ok(out)
}

fn file_type(path: &Path) -> Result<Option<FileType>, Declined> {
    match observe::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta.file_type())),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None)
        }
        Err(source) => Err(Declined::Unreadable {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn sort_names(names: &mut [String]) -> Result<(), String> {
    if let Some(name) = names.iter().find(|name| {
        name.starts_with(|c: char| c.is_ascii_whitespace() || c == '+' || c == '-')
            || name.bytes().take_while(u8::is_ascii_digit).count() > 18
    }) {
        return Err(name.clone());
    }
    names.sort_by(|left, right| compare(left, right));
    match names
        .windows(2)
        .find(|pair| compare(&pair[0], &pair[1]) == Ordering::Equal)
    {
        Some(pair) => Err(pair[1].clone()),
        None => Ok(()),
    }
}

fn compare(left: &str, right: &str) -> Ordering {
    match (numeric(left), numeric(right)) {
        (Some((left, left_rest)), Some((right, right_rest))) => left
            .cmp(&right)
            .then_with(|| left_rest.as_bytes().cmp(right_rest.as_bytes())),
        _ => left.as_bytes().cmp(right.as_bytes()),
    }
}

fn numeric(name: &str) -> Option<(u64, &str)> {
    let digits = name.bytes().take_while(u8::is_ascii_digit).count();
    let value = name[..digits].parse().ok()?;
    Some((value, &name[digits..]))
}

#[cfg(test)]
#[path = "../../tests/unit/integrations/path_helper_tests.rs"]
mod tests;
