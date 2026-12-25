//! One login zsh on a pty, started as a terminal starts it, from a scratch
//! `ZDOTDIR` whose startup files read the real ones with the `ZDOTDIR` a login
//! shell has, then a hook that dumps what it records to a file and kills the
//! shell. Whatever is left in the shell's session, or carries its marker
//! variable, is killed with it.

#![allow(
    clippy::disallowed_methods,
    reason = "reads its own scratch directories; a build that runs it is volatile unless its cache keeps the run"
)]

use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use glob::Pattern;
use nix::errno::Errno;
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use pty_process::Size;
use pty_process::blocking::{Command, Pty, open};

use super::env::{self, Vars};
use super::observe;
use super::session::Session;
use crate::diag::{Action, Error, IoContext, Result};
use crate::emit::compdump;
use crate::syntax::quote;

pub(crate) const TIMEOUT: Duration = Duration::from_secs(30);

const WITHHELD: &[&str] = &["ZSH_COMPDUMP", "PATH"];

const MARKER: &str = "__dzv_session";

const COMPDUMP_COPY: &str = ".zcompdump";

const STARTUP_FILES: [&str; 4] = [".zshenv", ".zprofile", ".zshrc", ".zlogin"];

const PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

const COMPDUMP: &str = "__dzv_compdump() {\n\
                        local _comp_dumpfile=${_comp_dumpfile-compinit.dump} __dzv_status\n\
                        [[ $_comp_dumpfile == @SCRATCH@/* ]] || _comp_dumpfile=@SCRATCH@/${_comp_dumpfile//\\//%}\n\
                        \\builtin unfunction compdump\n\
                        \\builtin autoload -Uz compdump\n\
                        compdump \"$@\"\n\
                        __dzv_status=$?\n\
                        \\builtin functions -c __dzv_compdump compdump\n\
                        return __dzv_status\n\
                        }\n\
                        \\builtin functions -c __dzv_compdump compdump\n\
                        \\builtin typeset -g _dot_zsh_dump_root=@SCRATCH@\n";

const RESTORE: &str = "if (( __dzv_zdotdir_set )); then ZDOTDIR=$__dzv_zdotdir; else \\builtin unset ZDOTDIR; fi\n\
                       [[ $__dzv_global_rcs == on ]] && \\builtin setopt global_rcs\n";

pub(crate) fn environment(caller: &Vars, ambient: &[String], passed: &[Pattern]) -> Vars {
    let mut env: Vars = caller
        .iter()
        .filter(|(name, _)| {
            let name = name.to_string_lossy();
            let wanted = env::login(&name)
                || env::terminal(&name)
                || env::session(&name)
                || ambient.iter().any(|ambient| *ambient == name)
                || passed.iter().any(|pattern| pattern.matches(&name));
            wanted && !WITHHELD.contains(&&*name)
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    env.insert("PATH".into(), PATH.into());
    env
}

pub(crate) enum Startup<'a> {
    Bundle(&'a [String], Option<&'a Path>),
    Sources,
}

impl Startup<'_> {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Startup::Bundle(..) => "bundle",
            Startup::Sources => "sources",
        }
    }
}

pub(crate) struct Launch<'a> {
    pub zsh: &'a Path,
    pub startup_dir: &'a Path,
    pub system_dir: &'a Path,
    pub env: Vars,
    pub compdump: Option<&'a Path>,
    pub kept: Option<&'a Path>,
}

pub(crate) fn run(
    launch: &Launch,
    scratch: &Path,
    startup: &Startup,
    hook: &str,
    timeout: Duration,
) -> Result<Vec<u8>> {
    observe::volatile();
    let label = startup.label();
    let zdotdir = prepare(launch, scratch, startup, hook).map_err(|source| Error::Prepare {
        label,
        source: Box::new(source),
    })?;
    let (pty, pts) = open().map_err(Error::pty(label))?;
    pty.resize(Size::new(50, 200)).map_err(Error::pty(label))?;
    let flags = fcntl(&pty, FcntlArg::F_GETFL).map_err(Error::pty(label))?;
    fcntl(
        &pty,
        FcntlArg::F_SETFL(OFlag::from_bits_retain(flags) | OFlag::O_NONBLOCK),
    )
    .map_err(Error::pty(label))?;
    let mut command = Command::new(launch.zsh)
        .arg0("-zsh")
        .env_clear()
        .envs(&launch.env)
        .env("ZDOTDIR", &zdotdir)
        .env("_ZO_DATA_DIR", scratch.join("zoxide"))
        .env("ZSH_COMPDUMP", zdotdir.join(COMPDUMP_COPY))
        .env(MARKER, scratch)
        .current_dir(&zdotdir);
    let term = launch.env.get(OsStr::new("TERM"));
    if term.is_none_or(|term| term.is_empty() || term == "dumb") {
        command = command.env("TERM", "xterm-256color");
    }
    if matches!(startup, Startup::Sources) {
        command = command.env("DOT_ZSH_SKIP", "1");
    }
    let child = command.spawn(pts).map_err(|source| Error::Spawn {
        label,
        zsh: launch.zsh.to_path_buf(),
        source,
    })?;
    let mut shell =
        Session::new(child, marker(scratch)).map_err(|source| Error::Wait { label, source })?;

    let deadline = Instant::now() + timeout;
    loop {
        drain(&pty).map_err(Error::pty(label))?;
        if shell
            .exited()
            .map_err(|source| Error::Wait { label, source })?
        {
            break;
        }
        if Instant::now() >= deadline {
            return Err(Error::TimedOut { label, timeout });
        }
    }
    let status = shell
        .end()
        .map_err(|source| Error::Wait { label, source })?;
    observe::disturbed();
    if let Some(kept) = launch.kept {
        keep(&zdotdir, kept).map_err(|source| Error::Prepare {
            label,
            source: Box::new(source),
        })?;
    }
    match std::fs::read(scratch.join("dump")) {
        Ok(dump) if !dump.is_empty() => Ok(dump),
        _ => Err(Error::NoDump { label, status }),
    }
}

fn marker(scratch: &Path) -> OsString {
    let mut marker = OsString::from(format!("{MARKER}="));
    marker.push(scratch);
    marker
}

fn prepare(launch: &Launch, scratch: &Path, startup: &Startup, hook_text: &str) -> Result<PathBuf> {
    let home = launch
        .env
        .get(OsStr::new("HOME"))
        .map(PathBuf::from)
        .ok_or(Error::NoHome)?;
    let zdotdir = scratch.join("zdotdir");
    let dump = scratch.join("dump");
    for stale in std::fs::read_dir(scratch).into_iter().flatten().flatten() {
        let stale = stale.path();
        let _ = std::fs::remove_dir_all(&stale).or_else(|_| std::fs::remove_file(&stale));
    }
    std::fs::create_dir_all(&zdotdir).context(Action::Create, &zdotdir)?;
    let copy = zdotdir.join(COMPDUMP_COPY);
    if let Some(kept) = launch.kept {
        for file in files(kept)? {
            copy_file(&file, &zdotdir.join(file.file_name().unwrap_or_default()))?;
        }
    }
    let word = |path: &Path| quote::word(&path.to_string_lossy());
    let completions = match startup {
        Startup::Bundle(dirs, _) => dirs
            .iter()
            .map(|dir| quote::word(dir))
            .collect::<Vec<_>>()
            .join(" "),
        Startup::Sources => String::new(),
    };
    let hook = scratch.join("hook.zsh");
    let text = hook_text
        .replace("@HISTFILE@", &word(&scratch.join("history")))
        .replace("@DUMP@", &word(&dump))
        .replace("@SCRATCH_COMPDUMP@", &word(&copy))
        .replace("@COMPDUMP@", &word(launch.compdump.unwrap_or(&copy)))
        .replace("@COMPLETIONS@", &completions);
    write(&hook, &text)?;
    let rc = match startup {
        Startup::Bundle(_, Some(bundle)) => bundle.to_path_buf(),
        _ => launch.startup_dir.join(".zshrc"),
    };
    startup_files(launch, &home, &zdotdir, &rc, &hook)?;
    Ok(zdotdir)
}

pub(crate) fn seed(dump: &Path, kept: &Path) -> Result<()> {
    let copy = kept.join(COMPDUMP_COPY);
    let pairs = [
        (dump.to_path_buf(), copy.clone()),
        (compdump::stamp(dump), compdump::stamp(&copy)),
        (compdump::wordcode(dump), compdump::wordcode(&copy)),
    ];
    for (from, to) in pairs.iter().filter(|(from, _)| from.is_file()) {
        copy_file(from, to)?;
    }
    Ok(())
}

pub(crate) fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .context(Action::Read, dir)?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    Ok(files)
}

fn keep(zdotdir: &Path, kept: &Path) -> Result<()> {
    for file in files(kept)? {
        std::fs::remove_file(&file).context(Action::Remove, &file)?;
    }
    let written = files(zdotdir)?.into_iter().filter(|file| {
        !STARTUP_FILES
            .iter()
            .any(|name| file.file_name() == Some(OsStr::new(name)))
    });
    for file in written {
        copy_file(&file, &kept.join(file.file_name().unwrap_or_default()))?;
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    let modified = std::fs::metadata(from)
        .and_then(|meta| meta.modified())
        .context(Action::Read, from)?;
    std::fs::copy(from, to).context(Action::Read, from)?;
    std::fs::File::open(to)
        .and_then(|file| file.set_modified(modified))
        .context(Action::Touch, to)
}

fn startup_files(
    launch: &Launch,
    home: &Path,
    zdotdir: &Path,
    rc: &Path,
    hook: &Path,
) -> Result<()> {
    let word = |path: &Path| quote::word(&path.to_string_lossy());
    let startup_dir = launch.startup_dir;
    // zsh reads another directory's .zshenv only when ZDOTDIR is set at login
    let (zshenv, initial) = match home.join(".zshenv").exists() || startup_dir == home {
        true => (
            home.join(".zshenv"),
            "__dzv_zdotdir_set=0 __dzv_zdotdir=".to_string(),
        ),
        false => (
            startup_dir.join(".zshenv"),
            format!("__dzv_zdotdir_set=1 __dzv_zdotdir={}", word(startup_dir)),
        ),
    };
    let read = |global: Option<&str>, file: &Path| {
        let global = global.map_or_else(String::new, |name| {
            let global = word(&launch.system_dir.join(name));
            format!("[[ -o rcs && -o global_rcs && -r {global} ]] && \\builtin source {global}\n")
        });
        format!(
            "{RESTORE}{global}[[ -o rcs && -r {file} ]] && \\builtin source {file}\n",
            file = word(file)
        )
    };
    let next = |global: Option<&str>, file: &Path| {
        format!(
            "{{\n{}}} always {{\n\
             __dzv_zdotdir_set=${{+ZDOTDIR}} __dzv_zdotdir=${{ZDOTDIR-}} __dzv_global_rcs=${{options[globalrcs]}}\n\
             \\builtin setopt no_global_rcs\n\
             ZDOTDIR={}\n\
             }}\n",
            read(global, file),
            word(zdotdir)
        )
    };
    write(
        &zdotdir.join(".zshenv"),
        &format!(
            "typeset -g {initial} __dzv_global_rcs=${{options[globalrcs]}}\n{}{}",
            COMPDUMP.replace("@SCRATCH@", &word(zdotdir)),
            next(None, &zshenv),
        ),
    )?;
    write(
        &zdotdir.join(".zprofile"),
        &next(Some("zprofile"), &startup_dir.join(".zprofile")),
    )?;
    write(
        &zdotdir.join(".zshrc"),
        &format!(
            "__dzv_load() {{ \\builtin emulate -L zsh -o no_aliases; \\builtin source {hook} }}\n\
             {}\\__dzv_load\n",
            next(Some("zshrc"), rc),
            hook = word(hook),
        ),
    )?;
    write(
        &zdotdir.join(".zlogin"),
        &read(Some("zlogin"), &startup_dir.join(".zlogin")),
    )
}

fn write(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).context(Action::Write, path)
}

fn drain(pty: &Pty) -> std::io::Result<()> {
    let mut descriptors = [PollFd::new(pty.as_fd(), PollFlags::POLLIN)];
    let _ = poll(&mut descriptors, PollTimeout::from(50_u16));
    let mut buffer = [0_u8; 8192];
    loop {
        match (&*pty).read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(error) if error.raw_os_error() == Some(Errno::EIO as i32) => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/shell_tests.rs"]
mod tests;
