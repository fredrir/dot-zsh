use std::hash::{BuildHasher, RandomState};
use std::num::NonZero;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use super::cache::{self, Cache, Key};
use super::env::{Inherited, Vars};
use super::fold::Folder;
use super::observe;
use crate::diag::ZshError;
use crate::eval::state::State;
use crate::syntax::script;

pub(crate) const TIMEOUT: Duration = Duration::from_secs(60);

const SAME_EXPANSION: &str = "eval \"$1\" && eval \"__dz_left() {\n$2\n}\" && setopt no_aliases && \
eval \"__dz_right() {\n$3\n}\" && [[ $functions[__dz_left] == \"$functions[__dz_right]\" ]] || exit\n\
unalias -m '*' 2>/dev/null; unalias -s -m '*' 2>/dev/null; setopt aliases\n\
eval \"$4\" && eval \"__dz_text() {\n$5\n}\" && setopt no_aliases && \
eval \"__dz_code() {\n$5\n}\" && [[ $functions[__dz_text] == \"$functions[__dz_code]\" ]] && print same";

pub(crate) struct Expansion<'a> {
    pub aliases: &'a str,
    pub original: &'a str,
    pub expanded: &'a str,
    pub seen: &'a str,
    pub protected: &'a str,
}

/// One expansion to ask zsh about, kept to be asked with others.
#[derive(Debug, Clone)]
pub(crate) struct Check {
    zsh: PathBuf,
    env: Vars,
    parts: [String; 5],
}

impl Check {
    pub(super) fn new(zsh: &Path, env: &Vars, parts: [&str; 5]) -> Self {
        Self {
            zsh: zsh.to_path_buf(),
            env: env.clone(),
            parts: parts.map(str::to_string),
        }
    }

    fn argv(&self) -> Vec<String> {
        let zsh = self.zsh.to_string_lossy().into_owned();
        let head = [zsh, "-fc".to_string(), SAME_EXPANSION.to_string()];
        let parts = self.parts.iter().cloned();
        head.into_iter()
            .chain(["zsh".to_string()])
            .chain(parts)
            .collect()
    }

    fn size(&self) -> usize {
        self.parts.iter().map(|part| part.len() + 1).sum()
    }
}

// the most a zsh asked several checks is given, well inside what the system
// lets one command line hold
const TOGETHER: usize = 192 * 1024;

// a zsh is not started for fewer checks than this while another could take them
const FEWEST: usize = 4;

pub(crate) fn same_expansion(zsh: &Path, expansion: &Expansion, folder: &mut Folder) -> bool {
    let program = zsh.to_string_lossy().into_owned();
    let parts = [
        expansion.aliases,
        expansion.original,
        expansion.expanded,
        expansion.seen,
        expansion.protected,
    ];
    let identity: Vec<String> = [program, "alias-expansion".to_string()]
        .into_iter()
        .chain(
            parts
                .iter()
                .map(|part| format!("{:016x}", script::hash(part))),
        )
        .collect();
    let env = folder.inherited.zsh();
    let key = Key::new(&identity, zsh, &env);
    let check = || Check::new(zsh, &env, parts);
    if key
        .as_ref()
        .is_some_and(|key| folder.cache.assume(key, check))
    {
        return true;
    }
    let argv = check().argv();
    matches!(
        folder.cache.get_or_run(key, || cache::run(&argv, zsh, &env, TIMEOUT)),
        Ok(Ok(output)) if same(&output)
    )
}

/// Whether what a check printed says zsh reads the expansion as the compiler
/// does.
pub(super) fn same(printed: &str) -> bool {
    printed.trim() == "same"
}

/// What zsh prints for each check that exits 0, as asking each of its own
/// zsh would give, from as few zsh processes as the processors and the length
/// of a command line allow. Each check runs in a command substitution of its
/// own, a subshell forked from a shell that has run none of them, so none
/// sees what another did and what one prints reaches no other's answer. A
/// check that leaves its subshell early is not answered, and a zsh whose
/// output is not one answer for each of its checks answers none of them.
pub(super) fn same_expansions(checks: &[Check]) -> Vec<Option<String>> {
    let processors = thread::available_parallelism().map_or(1, NonZero::get);
    let batches = batches(checks, checks.len().div_ceil(processors).max(FEWEST));
    let next = AtomicUsize::new(0);
    let asked = || {
        let mut answers = Vec::new();
        while let Some(batch) = batches.get(next.fetch_add(1, Ordering::Relaxed)) {
            answers.push((batch.start, asked_together(&checks[batch.clone()])));
        }
        answers
    };
    let mut printed = vec![None; checks.len()];
    let answers = thread::scope(|scope| {
        let others: Vec<_> = (1..processors.min(batches.len()))
            .filter_map(|_| {
                let apart = || observe::aside(asked);
                thread::Builder::new().spawn_scoped(scope, apart).ok()
            })
            .collect();
        let mut answers = asked();
        let others = others.into_iter().filter_map(|worker| worker.join().ok());
        answers.extend(others.flatten());
        answers
    });
    for (start, answers) in answers {
        printed[start..start + answers.len()].clone_from_slice(&answers);
    }
    printed
}

// runs of at most `most` checks for one zsh and environment
fn batches(checks: &[Check], most: usize) -> Vec<Range<usize>> {
    let mut batches: Vec<Range<usize>> = Vec::new();
    let mut size = 0;
    for (at, check) in checks.iter().enumerate() {
        let joins = batches.last().is_some_and(|batch| {
            let first = &checks[batch.start];
            (first.zsh == check.zsh && first.env == check.env)
                && batch.len() < most
                && size + check.size() <= TOGETHER
        });
        match batches.last_mut() {
            Some(batch) if joins => batch.end = at + 1,
            _ => {
                batches.push(at..at + 1);
                size = 0;
            }
        }
        size += check.size();
    }
    batches
}

fn asked_together(checks: &[Check]) -> Vec<Option<String>> {
    let unanswered = || vec![None; checks.len()];
    let Some(first) = checks.first() else {
        return Vec::new();
    };
    let mark = format!("{:016x}", RandomState::new().hash_one(checks.len()));
    let script = format!(
        "while (( $# >= 5 )); do\nprint -rn -- \"$(\n{SAME_EXPANSION}\n\
         print -rn -- {mark}$?\n)\"$'\\0'\nshift 5\ndone"
    );
    let argv: Vec<String> = [
        first.zsh.to_string_lossy().into_owned(),
        "-fc".to_string(),
        script,
        "zsh".to_string(),
    ]
    .into_iter()
    .chain(checks.iter().flat_map(|check| check.parts.iter().cloned()))
    .collect();
    match cache::run(&argv, &first.zsh, &first.env, TIMEOUT) {
        Ok(Ok(output)) => answers(&output, &mark, checks.len()).unwrap_or_else(unanswered),
        _ => unanswered(),
    }
}

// each check leaves what it printed, the mark and its status, then NUL; one
// that left its subshell early leaves no mark
fn answers(output: &str, mark: &str, count: usize) -> Option<Vec<Option<String>>> {
    let fields: Vec<&str> = output.split('\0').collect();
    if fields.len() != count + 1 || fields.last() != Some(&"") {
        return None;
    }
    let answer = |field: &&str| {
        let (printed, status) = field.rsplit_once(mark)?;
        (status == "0").then(|| printed.to_string())
    };
    Some(fields[..count].iter().map(answer).collect())
}

// Prints `same` when zsh makes one function of the text `$2` under its own
// emulation and under `emulate` with the words from `$3` on, and `other`
// when it does not. Before any of the text is made a function, the zsh `$1`
// reads it under both without running a command of it: a complete program
// cannot end the function it is put in and run what follows.
const SAME_READING: &str = "() {\n\
[[ -z \"$(print -r -- \"$2\" | \"$1\" -f -n 2>&1)\" ]] || return\n\
[[ -z \"$(print -r -- \"emulate ${(j: :)${(q)@[3,-1]}}\nsetopt no_exec\n$2\" | \"$1\" -f 2>&1)\" ]] || return\n\
local own=\"__dz_own() {\n$2\n}\" other=\"__dz_other() {\n$2\n}\"\n\
eval \"$own\" 2>/dev/null || return\n\
emulate \"$@[3,-1]\" -c \"$other\" 2>/dev/null || return\n\
[[ $functions[__dz_own] == \"$functions[__dz_other]\" ]]\n\
} \"$@\" && print same || print other";

// text longer than this is not asked about: it has to fit a command line
const LONGEST_READ: usize = 96 * 1024;

/// Whether zsh reads `text` under `emulate` with these words as it does
/// under its own emulation, which is how the build reads it: asked for the
/// function it makes of the text either way, it prints the same one.
pub(crate) fn reads_alike(
    zsh: &Path,
    emulation: &[String],
    text: &str,
    folder: &mut Folder,
) -> bool {
    if text.len() > LONGEST_READ {
        return false;
    }
    let program = zsh.to_string_lossy().into_owned();
    let head = [program.clone(), "emulation".to_string()];
    let digest = format!("{:016x}", script::hash(text));
    let identity: Vec<String> = head
        .into_iter()
        .chain(emulation.iter().cloned())
        .chain([digest])
        .collect();
    let script = [program.clone(), "-fc".to_string(), SAME_READING.to_string()];
    let asked = ["zsh".to_string(), program, text.to_string()];
    let argv: Vec<String> = script
        .into_iter()
        .chain(asked)
        .chain(emulation.iter().cloned())
        .collect();
    let env = folder.inherited.zsh();
    matches!(
        folder.cache.get_or_run(Key::new(&identity, zsh, &env), || {
            cache::run(&argv, zsh, &env, TIMEOUT)
        }),
        Ok(Ok(output)) if same(&output)
    )
}

pub(crate) fn loads_module(zsh: &Path, module: &str, folder: &mut Folder) -> bool {
    let program = zsh.to_string_lossy().into_owned();
    let identity = [program.clone(), "module".to_string(), module.to_string()];
    let argv = [
        program,
        "-fc".to_string(),
        "zmodload -- \"$1\" && print loaded".to_string(),
        "zsh".to_string(),
        module.to_string(),
    ];
    let env = folder.inherited.zsh();
    matches!(
        folder.cache.get_or_run(Key::new(&identity, zsh, &env), || {
            cache::run(&argv, zsh, &env, TIMEOUT)
        }),
        Ok(Ok(output)) if output.trim() == "loaded"
    )
}

/// The file `autoload` reads function `name` from in a zsh that has read no
/// startup file, when there is one.
pub(crate) fn autoloads(zsh: &Path, name: &str, folder: &mut Folder) -> Option<String> {
    let program = zsh.to_string_lossy().into_owned();
    let identity = [program.clone(), "autoload".to_string(), name.to_string()];
    let argv = [
        program,
        "-fc".to_string(),
        "autoload -Uz +X -- \"$1\" 2>/dev/null && print -r -- $functions_source[$1]".to_string(),
        "zsh".to_string(),
        name.to_string(),
    ];
    let env = folder.inherited.zsh();
    let found = folder.cache.get_or_run(Key::new(&identity, zsh, &env), || {
        cache::run(&argv, zsh, &env, TIMEOUT)
    });
    match found {
        Ok(Ok(output)) => Some(output.trim().to_string()).filter(|file| file.starts_with('/')),
        _ => None,
    }
}

pub(crate) fn shell(login: Option<&Path>, search: &State) -> Option<PathBuf> {
    login
        .filter(|shell| {
            shell
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("zsh"))
        })
        .and_then(|shell| search.command(&shell.to_string_lossy()).flatten())
        .or_else(|| search.command("zsh").flatten())
}

pub(crate) fn shell_version(
    zsh: &Path,
    cache: &mut Cache,
    inherited: &Inherited,
) -> Result<String, ZshError> {
    let argv = [
        zsh.to_string_lossy().into_owned(),
        "-fc".to_string(),
        "print -r -- $ZSH_VERSION".to_string(),
    ];
    let env = inherited.zsh();
    let output = cache
        .get_or_run(Key::new(&argv, zsh, &env), || {
            cache::run(&argv, zsh, &env, TIMEOUT)
        })
        .map_err(|error| error.to_string())
        .and_then(|outcome| outcome)
        .map_err(ZshError::VersionFailed)?;
    match output.trim() {
        "" => Err(ZshError::VersionUnknown(zsh.to_path_buf())),
        version => Ok(version.to_string()),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/probe_tests.rs"]
mod tests;
