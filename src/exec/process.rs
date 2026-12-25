//! Runs a command in its own process group and captures bounded output; the
//! group is killed once the command exits, so descendants holding its pipes
//! cannot stall the read, and when the timeout passes. A command closes its
//! pipes a moment before it can be reaped, so that wait starts short.

use std::io::{self, ErrorKind, Read};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use super::observe;

const STDOUT_LIMIT: usize = 1024 * 1024;
const STDERR_LIMIT: usize = 64 * 1024;

const TICK: Duration = Duration::from_millis(5);

const REAP: Duration = Duration::from_micros(20);

#[derive(Debug)]
pub(crate) struct Captured {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
}

pub(crate) fn output(command: &mut Command, timeout: Duration) -> io::Result<Captured> {
    observe::volatile();
    if timeout.is_zero() {
        return Err(io::Error::new(ErrorKind::TimedOut, "command timed out"));
    }
    let started = Instant::now();
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut group = Group::spawn(command)?;
    let mut stdout = Pipe::new(group.child.stdout.take(), STDOUT_LIMIT)?;
    let mut stderr = Pipe::new(group.child.stderr.take(), STDERR_LIMIT)?;
    let mut status = None;
    let mut reap = Reap::default();
    loop {
        let progress = stdout.drain()? | stderr.drain()?;
        if status.is_none() {
            status = group.child.try_wait()?;
            if status.is_some() {
                group.kill();
            }
        }
        if let Some(status) = status
            && stdout.ended
            && stderr.ended
        {
            observe::disturbed();
            return Ok(Captured {
                status,
                stdout: stdout.bytes,
                stderr: stderr.bytes,
                stdout_truncated: stdout.truncated,
            });
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(io::Error::new(ErrorKind::TimedOut, "command timed out"));
        }
        if stdout.ended && stderr.ended {
            std::thread::sleep(reap.wait().min(remaining));
        } else if !progress {
            let mut ready: Vec<PollFd> = [
                (!stdout.ended).then(|| stdout.reader.as_fd()),
                (!stderr.ended).then(|| stderr.reader.as_fd()),
            ]
            .into_iter()
            .flatten()
            .map(|fd| PollFd::new(fd, PollFlags::POLLIN))
            .collect();
            let wait = PollTimeout::try_from(TICK.min(remaining)).map_err(io::Error::other)?;
            match poll(&mut ready, wait) {
                Ok(_) | Err(Errno::EINTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// The waits for a command that has closed its pipes and cannot be reaped
/// yet: short at first, since it ends a moment later, each twice the one
/// before and none longer than a tick.
struct Reap(Duration);

impl Default for Reap {
    fn default() -> Self {
        Self(REAP)
    }
}

impl Reap {
    fn wait(&mut self) -> Duration {
        let wait = self.0;
        self.0 = (wait * 2).min(TICK);
        wait
    }
}

struct Group {
    child: Child,
    killed: bool,
}

impl Group {
    #[expect(clippy::disallowed_methods, reason = "the one place a command starts")]
    fn spawn(command: &mut Command) -> io::Result<Self> {
        Ok(Self {
            child: command.process_group(0).spawn()?,
            killed: false,
        })
    }

    fn kill(&mut self) {
        if self.killed {
            return;
        }
        if let Ok(pid) = i32::try_from(self.child.id()) {
            let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
        }
        self.killed = true;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Pipe<R> {
    reader: R,
    bytes: Vec<u8>,
    limit: usize,
    truncated: bool,
    ended: bool,
}

impl<R: Read + AsFd> Pipe<R> {
    fn new(reader: Option<R>, limit: usize) -> io::Result<Self> {
        let reader = reader.ok_or_else(|| io::Error::other("pipe missing"))?;
        let flags = OFlag::from_bits_truncate(fcntl(&reader, FcntlArg::F_GETFL)?);
        fcntl(&reader, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))?;
        Ok(Self {
            reader,
            bytes: Vec::new(),
            limit,
            truncated: false,
            ended: false,
        })
    }

    fn drain(&mut self) -> io::Result<bool> {
        let mut buffer = [0_u8; 8192];
        let mut progress = false;
        for _ in 0..64 {
            match self.reader.read(&mut buffer) {
                Ok(0) => {
                    self.ended = true;
                    return Ok(progress);
                }
                Ok(count) => {
                    progress = true;
                    let kept = count.min(self.limit.saturating_sub(self.bytes.len()));
                    self.bytes.extend_from_slice(&buffer[..kept]);
                    self.truncated |= kept < count;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(progress),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(progress)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/process_tests.rs"]
mod tests;
