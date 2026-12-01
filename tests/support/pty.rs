use std::io::{ErrorKind, Read};
use std::os::fd::AsFd;

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use pty_process::Size;
use pty_process::blocking::{Pts, Pty, open};

/// A pty of `rows` by `cols` whose reads never block.
pub fn open_pty(rows: u16, cols: u16) -> (Pty, Pts) {
    let (pty, pts) = open().expect("the pty opens");
    pty.resize(Size::new(rows, cols)).unwrap();
    let flags = OFlag::from_bits_retain(fcntl(&pty, FcntlArg::F_GETFL).unwrap());
    fcntl(&pty, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK)).unwrap();
    (pty, pts)
}

/// Appends what `pty` has to `output`, waiting up to `timeout_ms` for the first byte.
pub fn read_available(pty: &Pty, output: &mut Vec<u8>, timeout_ms: u16) {
    let mut descriptors = [PollFd::new(pty.as_fd(), PollFlags::POLLIN)];
    let _ = poll(&mut descriptors, PollTimeout::from(timeout_ms));
    let mut buffer = [0_u8; 4096];
    loop {
        match (&*pty).read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => output.extend_from_slice(&buffer[..read]),
            Err(error) if error.kind() == ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if error.raw_os_error() == Some(Errno::EIO as i32) => break,
            Err(error) => panic!("read pty: {error}"),
        }
    }
}
