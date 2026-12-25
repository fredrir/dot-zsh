use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::exec::cache::{Cache, Unkept};
use crate::exec::env::Vars;

const ALIASES: &str = "alias ll='ls -l'";

fn key(name: &str) -> Key {
    Key::new(&[name.to_string()], Path::new("/bin/sh"), &Vars::new()).unwrap()
}

fn check(expanded: &str) -> Check {
    let zsh = crate::verify::shell_path(&crate::build::Environment::capture()).unwrap();
    let env = Vars::from([(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))]);
    Check::new(&zsh, &env, [ALIASES, "ll", expanded, "", "x"])
}

fn ahead() -> (Cache, Rc<Cell<bool>>) {
    let taken = Rc::new(Cell::new(false));
    (Cache::default().ahead(&taken), taken)
}

fn ran(cache: &mut Cache, name: &str) -> (Outcome, bool) {
    let mut ran = false;
    let outcome = cache.get_or_run(Some(key(name)), || {
        ran = true;
        Ok::<_, String>(Ok("ran".to_string()))
    });
    (outcome.unwrap(), ran)
}

#[test]
fn a_check_taken_for_granted_is_kept_as_asked_once_zsh_agrees() {
    let (mut cache, taken) = ahead();
    assert!(!taken.get());
    assert!(cache.assume(&key("one"), || check("ls -l")));
    assert!(cache.assume(&key("one"), || check("never asked")));
    assert!(taken.get());
    assert!(cache.settle());
    assert_eq!(ran(&mut cache, "one"), (Ok("same\n".to_string()), false));
    assert!(!cache.assume(&key("one"), || check("ls -l")));
}

#[test]
fn a_check_zsh_answers_otherwise_drops_the_compile_and_is_asked_again() {
    let (mut cache, _) = ahead();
    let again = cache.again();
    assert!(cache.assume(&key("same"), || check("ls -l")));
    assert!(cache.assume(&key("other"), || check("ls")));
    assert_eq!(ran(&mut cache, "command"), (Ok("ran".to_string()), true));
    assert!(!cache.settle());

    let mut again = again.knowing(Some(cache));
    assert!(!again.assume(&key("same"), || check("ls -l")));
    assert!(!again.assume(&key("other"), || check("ls")));
    assert_eq!(ran(&mut again, "same"), (Ok("same\n".to_string()), false));
    assert_eq!(ran(&mut again, "command"), (Ok("ran".to_string()), false));
    assert_eq!(ran(&mut again, "other"), (Ok("ran".to_string()), true));
}

#[test]
fn an_answer_that_is_not_the_one_taken_for_granted_does_not_hold() {
    let (mut cache, _) = ahead();
    let zsh = crate::verify::shell_path(&crate::build::Environment::capture()).unwrap();
    let prints = Check::new(&zsh, &Vars::new(), ["", "}; print other; {", "", "", "x"]);
    assert!(cache.assume(&key("prints"), || prints));
    assert!(!cache.settle());
    let other = Ok("other\nsame\n".to_string());
    assert_eq!(ran(&mut cache, "prints"), (other, false));
}

#[test]
fn nothing_is_taken_for_granted_without_leave_or_of_what_is_known() {
    let mut plain = Cache::default();
    assert!(!plain.assume(&key("one"), || check("ls -l")));
    assert!(!plain.start(&key("job"), || Some(Ok(String::new()))));
    assert!(plain.settle());

    let (mut cache, taken) = ahead();
    assert_eq!(ran(&mut cache, "one"), (Ok("ran".to_string()), true));
    assert!(!cache.assume(&key("one"), || check("ls -l")));
    assert!(!cache.start(&key("one"), || Some(Ok(String::new()))));
    assert!(!taken.get());
    assert!(cache.settle());
}

#[test]
fn a_job_runs_beside_and_what_it_wrote_is_kept_as_run_in_turn() {
    let (mut cache, taken) = ahead();
    assert!(cache.start(&key("job"), || Some(Ok("text".to_string()))));
    assert!(cache.start(&key("job"), || Some(Err("started once".to_string()))));
    assert!(taken.get());
    assert_eq!(cache.wrote(&key("job")), None);
    cache.join();
    assert_eq!(cache.wrote(&key("job")).map(String::as_str), Some("text"));
    assert!(cache.settle());
    assert_eq!(ran(&mut cache, "job"), (Ok("text".to_string()), false));
}

#[test]
fn a_job_that_wrote_nothing_drops_the_compile_and_nothing_more_starts() {
    for failure in [None, Some(Err("job wrote no file".to_string()))] {
        let (mut cache, _) = ahead();
        let again = cache.again();
        assert!(cache.start(&key("job"), move || failure));
        cache.join();
        assert_eq!(cache.wrote(&key("job")), None);
        let started = Arc::new(AtomicBool::new(false));
        let later = Arc::clone(&started);
        assert!(cache.start(&key("later"), move || {
            later.store(true, Ordering::Relaxed);
            Some(Ok(String::new()))
        }));
        assert!(cache.assume(&key("check"), || check("ls -l")));
        assert!(!cache.settle());
        assert!(!started.load(Ordering::Relaxed));

        let mut again = again.knowing(Some(cache));
        assert_eq!(ran(&mut again, "job"), (Ok("ran".to_string()), true));
        assert_eq!(ran(&mut again, "check"), (Ok("ran".to_string()), true));
    }
}

#[test]
fn a_job_still_running_when_the_compile_is_asked_about_drops_it() {
    let (mut cache, _) = ahead();
    assert!(cache.start(&key("job"), || Some(Ok("text".to_string()))));
    assert!(!cache.settle());
}

#[test]
fn a_command_the_cache_does_not_keep_is_not_run_again_after_a_dropped_compile() {
    let unkept = |cache: &mut Cache, keep: bool, printed: &str| {
        let command = Unkept::new(
            &["tool".to_string()],
            Path::new("/bin/sh"),
            &Vars::new(),
            keep,
        );
        let mut ran = false;
        let outcome = cache.run_unkept(command, || {
            ran = true;
            Ok::<_, String>(Ok(printed.to_string()))
        });
        (outcome.unwrap(), ran)
    };
    let (mut dropped, _) = ahead();
    let again = dropped.again();
    assert_eq!(
        unkept(&mut dropped, false, "one"),
        (Ok("one".to_string()), true)
    );
    assert_eq!(
        unkept(&mut dropped, true, "kept"),
        (Ok("kept".to_string()), true)
    );
    assert_eq!(
        unkept(&mut dropped, false, "two"),
        (Ok("two".to_string()), true)
    );

    let mut again = again.knowing(Some(dropped));
    let ((outcome, ran), trace) = observe::record(|| unkept(&mut again, false, "never"));
    assert_eq!((outcome, ran), (Ok("two".to_string()), false));
    assert!(trace.volatile);
    assert_eq!(
        unkept(&mut again, true, "never"),
        (Ok("kept".to_string()), false)
    );

    let mut plain = Cache::default();
    assert!(unkept(&mut plain, true, "one").1 && unkept(&mut plain, true, "two").1);
    let mut after = Cache::default().knowing(Some(plain));
    assert_eq!(
        unkept(&mut after, true, "run"),
        (Ok("run".to_string()), true)
    );
}
