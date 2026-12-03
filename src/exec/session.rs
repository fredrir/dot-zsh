//! A shell on a pty leads its own session. Once it has exited, and before it is
//! reaped, every process left in that session or carrying its marker variable is
//! killed: until the reap, neither the shell's pid nor its session id can be
//! taken by another process.

use std::ffi::OsString;
use std::io;
use std::process::{Child, ExitStatus};
use std::time::Duration;

use nix::sys::signal::{Signal, kill};
use sysinfo::{ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};

pub(super) struct Session {
    child: Child,
    marker: OsString,
    exit: Exit,
    reaped: Option<ExitStatus>,
}

impl Session {
    pub(super) fn new(mut child: Child, marker: OsString) -> io::Result<Self> {
        match Exit::watch(child.id()) {
            Ok(exit) => Ok(Self {
                child,
                marker,
                exit,
                reaped: None,
            }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    pub(super) fn exited(&mut self) -> io::Result<bool> {
        Ok(self.exit.happened()?)
    }

    pub(super) fn end(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.reaped {
            return Ok(status);
        }
        let _ = self.child.kill();
        self.sweep();
        let status = self.child.wait()?;
        self.reaped = Some(status);
        Ok(status)
    }

    fn sweep(&self) {
        let Ok(mut system) = System::new() else {
            return;
        };
        let leader = sysinfo::Pid::from_u32(self.child.id());
        for _ in 0..100 {
            system.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::nothing().with_environ(UpdateKind::Always),
            );
            let members: Vec<i32> = system
                .processes()
                .values()
                .filter(|process| {
                    process.pid() != leader
                        && process.status() != ProcessStatus::Zombie
                        && (process.session_id() == Some(leader)
                            || process.environ().contains(&self.marker))
                })
                .filter_map(|process| i32::try_from(process.pid().as_u32()).ok())
                .collect();
            if members.is_empty() {
                return;
            }
            for member in members {
                let _ = kill(nix::unistd::Pid::from_raw(member), Signal::SIGKILL);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

#[cfg(target_os = "linux")]
struct Exit(nix::unistd::Pid);

#[cfg(target_os = "linux")]
impl Exit {
    fn watch(pid: u32) -> io::Result<Self> {
        let pid = i32::try_from(pid).map_err(io::Error::other)?;
        Ok(Self(nix::unistd::Pid::from_raw(pid)))
    }

    fn happened(&mut self) -> nix::Result<bool> {
        use nix::errno::Errno;
        use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
        let flags = WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT;
        match waitid(Id::Pid(self.0), flags) {
            Ok(WaitStatus::StillAlive) | Err(Errno::EINTR) => Ok(false),
            Ok(_) => Ok(true),
            Err(error) => Err(error),
        }
    }
}

#[cfg(not(target_os = "linux"))]
struct Exit(Option<nix::sys::event::Kqueue>);

#[cfg(not(target_os = "linux"))]
impl Exit {
    fn watch(pid: u32) -> io::Result<Self> {
        use nix::errno::Errno;
        use nix::sys::event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue};
        let queue = Kqueue::new()?;
        let exit = KEvent::new(
            usize::try_from(pid).map_err(io::Error::other)?,
            EventFilter::EVFILT_PROC,
            EvFlags::EV_ADD,
            FilterFlag::NOTE_EXIT,
            0,
            0,
        );
        match queue.kevent(&[exit], &mut [], None) {
            Ok(_) => Ok(Self(Some(queue))),
            Err(Errno::ESRCH) => Ok(Self(None)),
            Err(error) => Err(error.into()),
        }
    }

    fn happened(&mut self) -> nix::Result<bool> {
        use nix::errno::Errno;
        use nix::libc::timespec;
        use nix::sys::event::{EvFlags, EventFilter, FilterFlag, KEvent};
        let Some(queue) = &self.0 else {
            return Ok(true);
        };
        let mut events = [KEvent::new(
            0,
            EventFilter::EVFILT_PROC,
            EvFlags::empty(),
            FilterFlag::empty(),
            0,
            0,
        )];
        let now = timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        match queue.kevent(&[], &mut events, Some(now)) {
            Ok(0) | Err(Errno::EINTR) => Ok(false),
            Ok(_) => {
                self.0 = None;
                Ok(true)
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/session_tests.rs"]
mod tests;
