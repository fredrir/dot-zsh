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

#[test]
fn a_command_that_closes_its_pipes_is_waited_for_until_it_exits() {
    let started = Instant::now();
    let result = output(
        &mut sh("exec >&- 2>&-; sleep 0.2; exit 3"),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(result.status.code(), Some(3));
    assert!(started.elapsed() >= Duration::from_millis(200));

    let started = Instant::now();
    let error = output(
        &mut sh("exec >&- 2>&-; sleep 30"),
        Duration::from_millis(50),
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_command_that_closed_its_pipes_is_asked_about_many_times_within_a_tick() {
    let mut reap = Reap::default();
    let waits: Vec<Duration> = (0..16).map(|_| reap.wait()).collect();
    assert_eq!(waits[0], REAP);
    let doubles = |pair: &[Duration]| pair[1] == (pair[0] * 2).min(TICK);
    assert!(waits.windows(2).all(doubles), "{waits:?}");
    assert_eq!(waits[15], TICK);
    let mut waited = Duration::ZERO;
    let within = waits.iter().take_while(|wait| {
        waited += **wait;
        waited < TICK
    });
    assert!(within.count() >= 7, "{waits:?}");

    let ended = output(&mut Command::new("true"), Duration::from_secs(5)).unwrap();
    assert!(ended.status.success() && ended.stdout.is_empty());
}
