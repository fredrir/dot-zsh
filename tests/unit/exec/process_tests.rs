use std::process::Command;
use std::time::{Duration, Instant};

use super::*;

fn sh(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

#[test]
fn both_pipes_and_the_exit_status_are_captured() {
    let result = output(
        &mut sh("printf out; printf err >&2; exit 7"),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(result.status.code(), Some(7));
    assert_eq!(result.stdout, b"out");
    assert_eq!(result.stderr, b"err");
    assert!(!result.stdout_truncated);
}

#[test]
fn output_past_the_limits_is_drained_and_dropped() {
    let result = output(
        &mut sh("head -c 2000000 /dev/zero; head -c 200000 /dev/zero >&2"),
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout.len(), STDOUT_LIMIT);
    assert_eq!(result.stderr.len(), STDERR_LIMIT);
    assert!(result.stdout_truncated);
}

#[test]
fn the_timeout_covers_descendants_holding_the_pipes() {
    let started = Instant::now();
    let error = output(&mut sh("sleep 30 & wait"), Duration::from_millis(50)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn descendants_left_running_do_not_hold_the_read_open() {
    let started = Instant::now();
    let result = output(
        &mut sh("sleep 30 & printf done; exit 0"),
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"done");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_zero_timeout_never_starts_the_command() {
    let error = output(&mut sh("exit 0"), Duration::ZERO).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
}
