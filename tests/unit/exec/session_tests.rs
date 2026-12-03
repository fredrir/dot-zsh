use std::os::unix::process::ExitStatusExt;
use std::time::Instant;

use super::*;

#[test]
fn an_exited_shell_is_seen_before_it_is_reaped() {
    let child = std::process::Command::new("/bin/sh")
        .args(["-c", "exit 3"])
        .spawn()
        .unwrap();
    let pid = nix::unistd::Pid::from_raw(i32::try_from(child.id()).unwrap());
    let mut session = Session::new(child, OsString::from("__dzv_session=/nowhere")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !session.exited().unwrap() {
        assert!(Instant::now() < deadline, "exit not seen");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(kill(pid, None), Ok(()));
    let status = session.end().unwrap();
    assert_eq!(status.code(), Some(3), "{status:?}");
    assert_eq!(session.end().unwrap().into_raw(), status.into_raw());
}
