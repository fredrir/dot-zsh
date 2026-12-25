use std::os::unix::fs::symlink;
use std::process::Command;
use std::time::Duration;

use super::*;
use crate::exec::process;

fn seen(trace: Trace) -> Vec<(Question, u64)> {
    trace.seen.into_iter().collect()
}

fn asked<T>(run: impl FnOnce() -> T) -> Vec<(Question, u64)> {
    let (_, trace) = record(run);
    assert!(!trace.volatile);
    seen(trace)
}

fn first_changed(seen: &[(Question, u64)]) -> Option<Question> {
    changed(seen, |_| None).cloned()
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn each_question_is_recorded_once_with_its_answer() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    fs::write(&file, "text").unwrap();
    let seen = asked(|| {
        assert!(exists(&file));
        assert!(exists(&file));
        assert!(is_file(&file));
        assert!(!is_dir(&file));
        assert_eq!(read_to_string(&file).unwrap(), "text");
    });
    assert_eq!(
        seen.iter()
            .map(|(question, _)| question)
            .collect::<Vec<_>>(),
        [
            &Question::Exists(file.clone()),
            &Question::File(file.clone()),
            &Question::Dir(file.clone()),
            &Question::Content(file.clone()),
        ]
    );
    assert_eq!(first_changed(&seen), None);
}

#[test]
fn nothing_is_recorded_outside_a_record_and_the_answers_are_the_same() {
    let root = tempfile::tempdir().unwrap();
    assert!(is_dir(root.path()));
    assert!(read(&root.path().join("missing")).is_err());
    volatile();
    let seen = asked(|| ());
    assert!(seen.is_empty());
}

#[test]
fn content_is_compared_and_not_its_timestamp() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    fs::write(&file, "one").unwrap();
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let seen = asked(|| read(&file).unwrap());

    fs::write(&file, "one").unwrap();
    assert_eq!(first_changed(&seen), None);

    fs::write(&file, "two").unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(first_changed(&seen), Some(Question::Content(file.clone())));

    fs::remove_file(&file).unwrap();
    assert_eq!(first_changed(&seen), Some(Question::Content(file)));
}

#[test]
fn a_file_that_cannot_be_read_is_an_answer_too() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    let seen = asked(|| {
        assert!(read(&file).is_err());
        assert!(head(&file, 2).is_none());
        assert!(metadata(&file).is_err());
        assert!(canonicalize(&file).is_err());
        assert!(read_dir(&file).is_err());
    });
    assert_eq!(seen.len(), 5);
    assert_eq!(first_changed(&seen), None);
    fs::write(&file, "").unwrap();
    for (index, item) in seen.iter().enumerate() {
        assert!(
            first_changed(std::slice::from_ref(item)).is_some(),
            "{index}: {item:?}"
        );
    }
}

#[test]
fn what_a_path_names_is_asked_as_the_build_asked_it() {
    let root = tempfile::tempdir().unwrap();
    let (file, link, dir) = (
        root.path().join("file"),
        root.path().join("link"),
        root.path().join("dir"),
    );
    fs::write(&file, "#!/bin/sh\n").unwrap();
    set_mode(&file, 0o644);
    symlink(root.path().join("nowhere"), &link).unwrap();
    fs::create_dir(&dir).unwrap();
    let seen = asked(|| {
        assert!(!exists(&link));
        assert!(is_present(&link));
        assert!(!is_executable(&file));
        assert!(opens(&file));
        assert!(!opens(&dir));
        assert!(access(&file, AccessFlags::R_OK));
        assert_eq!(head(&file, 2).unwrap(), b"#!");
        assert_eq!(
            canonicalize(&file).unwrap(),
            fs::canonicalize(&file).unwrap()
        );
        assert_eq!(
            symlink_metadata(&link).unwrap().file_type(),
            FileType::Symlink
        );
        assert_eq!(metadata(&file).unwrap().len(), 10);
    });
    assert_eq!(first_changed(&seen), None);

    set_mode(&file, 0o755);
    assert_eq!(
        changed(&seen, |_| None),
        Some(&Question::Executable(file.clone()))
    );
    set_mode(&file, 0o644);
    assert_eq!(first_changed(&seen), None);

    fs::write(root.path().join("nowhere"), "").unwrap();
    assert_eq!(first_changed(&seen), Some(Question::Exists(link)));
}

#[test]
fn a_listing_is_the_names_that_match_and_no_others() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("_git"), "").unwrap();
    fs::write(root.path().join("notes"), "").unwrap();
    let names = |entries: Entries| -> Vec<OsString> {
        let mut names: Vec<OsString> = entries.map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        names
    };
    let seen = asked(|| {
        assert_eq!(names(read_dir(root.path()).unwrap()), ["_git", "notes"]);
        assert_eq!(names(read_dir_named(root.path(), "_").unwrap()), ["_git"]);
        assert_eq!(
            names(read_dir_matching(root.path(), "n*s").unwrap()),
            ["notes"]
        );
    });
    let [all, prefixed, matching] = seen.as_slice() else {
        panic!("{seen:?}");
    };
    let holds = |item: &(Question, u64)| first_changed(std::slice::from_ref(item)).is_none();

    fs::write(root.path().join("other"), "").unwrap();
    assert!(!holds(all) && holds(prefixed) && holds(matching));
    fs::write(root.path().join("_gh"), "").unwrap();
    assert!(!holds(prefixed) && holds(matching));
    fs::rename(root.path().join("notes"), root.path().join("names")).unwrap();
    assert!(!holds(matching));
}

#[test]
fn what_runs_aside_is_not_recorded() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    let ((), trace) = record(|| {
        aside(|| {
            assert!(!exists(&file));
            volatile();
            let _ = now();
            aside(|| assert!(!is_file(&file)));
            assert!(!is_dir(&file));
        });
        assert!(!is_present(&file));
    });
    assert!(!trace.volatile);
    assert_eq!(
        seen(trace)
            .into_iter()
            .map(|(question, _)| question)
            .collect::<Vec<_>>(),
        [Question::Present(file)]
    );
}

#[test]
fn a_question_answered_two_ways_makes_the_record_volatile() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    let ((), trace) = record(|| {
        assert!(!exists(&file));
        fs::write(&file, "").unwrap();
        assert!(exists(&file));
    });
    assert!(trace.volatile);
}

#[test]
fn the_clock_and_a_command_run_outside_the_cache_make_the_record_volatile() {
    let (_, clock) = record(now);
    assert!(clock.volatile);
    let (ran, command) =
        record(|| process::output(&mut Command::new("true"), Duration::from_secs(5)));
    assert!(ran.unwrap().status.success());
    assert!(command.volatile);
    let (ran, untimed) = record(|| process::output(&mut Command::new("true"), Duration::ZERO));
    assert!(ran.is_err() && untimed.volatile);
    let ((), marked) = record(volatile);
    assert!(marked.volatile);
}

#[test]
fn a_file_the_build_wrote_is_recorded_as_written() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    fs::write(&file, "before").unwrap();
    let seen = asked(|| {
        assert_eq!(read(&file).unwrap(), b"before");
        aside(|| {
            fs::write(&file, "after").unwrap();
            wrote(&file, b"after");
        });
    });
    assert_eq!(first_changed(&seen), None);
    fs::write(&file, "before").unwrap();
    assert_eq!(first_changed(&seen), Some(Question::Content(file)));
}

#[test]
fn an_answer_told_is_asked_of_whoever_told_it() {
    let variable = Question::Variable("NAME".to_string());
    let seen = asked(|| told(variable.clone(), 7));
    assert_eq!(
        changed(&seen, |question| (*question == variable).then_some(7)),
        None
    );
    assert_eq!(
        changed(&seen, |question| (*question == variable).then_some(8)),
        Some(&variable)
    );
    assert_eq!(changed(&seen, |_| None), Some(&variable));
}

#[test]
fn only_a_relative_path_made_absolute_asks_for_the_working_directory() {
    let root = tempfile::tempdir().unwrap();
    let seen = asked(|| {
        assert_eq!(absolute(root.path()).unwrap(), root.path());
        assert!(!is_dir(Path::new("no/such/directory")));
    });
    assert_eq!(
        seen.iter()
            .map(|(question, _)| question)
            .collect::<Vec<_>>(),
        [&Question::Dir(PathBuf::from("no/such/directory"))]
    );
    let seen = asked(|| absolute(Path::new("config.toml")).unwrap());
    assert_eq!(
        seen.iter()
            .map(|(question, _)| question)
            .collect::<Vec<_>>(),
        [&Question::Cwd]
    );
    assert_eq!(first_changed(&seen), None);
}

#[test]
fn a_record_inside_another_makes_the_outer_one_volatile() {
    let root = tempfile::tempdir().unwrap();
    let ((), outer) = record(|| {
        let (found, inner) = record(|| exists(root.path()));
        assert!(found && !inner.volatile && inner.seen.len() == 1);
    });
    assert!(outer.volatile && outer.seen.is_empty());
}

#[test]
fn digests_tell_apart_what_is_joined_differently() {
    let joined = |parts: &[&str]| {
        parts
            .iter()
            .fold(Digest::new(b'n'), |digest, part| {
                digest.bytes(part.as_bytes())
            })
            .finish()
    };
    assert_ne!(joined(&["ab", "c"]), joined(&["a", "bc"]));
    assert_ne!(joined(&["abc"]), joined(&["abc", ""]));
    assert_ne!(
        Digest::new(b'a').bytes(b"x").finish(),
        Digest::new(b'b').bytes(b"x").finish()
    );
}

#[test]
fn times_before_1970_are_told_apart() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    fs::write(&file, "text").unwrap();
    let aged = |years: u64| {
        let before = SystemTime::UNIX_EPOCH - Duration::from_secs(years * 365 * 24 * 60 * 60);
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(before)
            .unwrap();
    };
    aged(10);
    let seen = asked(|| {
        metadata(&file).unwrap();
        symlink_metadata(&file).unwrap();
    });
    assert_eq!(first_changed(&seen), None);
    aged(11);
    assert_eq!(first_changed(&seen), Some(Question::Stat(file.clone())));
    aged(10);
    assert_eq!(first_changed(&seen), None);
}

#[test]
fn an_attempt_that_comes_back_with_nothing_asked_nothing() {
    let root = tempfile::tempdir().unwrap();
    let (kept, dropped) = (root.path().join("kept"), root.path().join("dropped"));
    let ((), trace) = record(|| {
        assert!(!exists(&kept));
        assert_eq!(attempt(|| exists(&dropped).then_some(())), None);
        assert_eq!(attempt(|| Some(is_file(&kept))), Some(false));
    });
    assert!(!trace.volatile);
    let asked: Vec<Question> = trace.seen.into_keys().collect();
    assert_eq!(
        asked,
        [Question::Exists(kept.clone()), Question::File(kept)]
    );

    let ((), trace) = record(|| {
        let nothing = attempt(|| {
            volatile();
            None::<()>
        });
        assert_eq!(nothing, None);
    });
    assert!(!trace.volatile && trace.seen.is_empty());
    let (kept, trace) = record(|| {
        attempt(|| {
            volatile();
            Some(2)
        })
    });
    assert!(trace.volatile && kept == Some(2));
    assert_eq!(attempt(|| Some(1)), Some(1));
}

#[test]
fn a_read_on_a_thread_that_did_not_set_it_aside_leaves_the_record_volatile() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    let beside = |own: bool| {
        let file = file.clone();
        let read = move || match own {
            true => aside(|| exists(&file)),
            false => exists(&file),
        };
        std::thread::spawn(read).join().unwrap()
    };

    let (found, trace) = record(|| beside(true));
    assert!(!found && !trace.volatile && trace.seen.is_empty());
    let (found, trace) = record(|| beside(false));
    assert!(!found && trace.volatile && trace.seen.is_empty());
    let (found, trace) = record(|| exists(&file));
    assert!(!found && !trace.volatile && trace.seen.len() == 1);

    assert!(!beside(false));
    let ((), trace) = record(|| ());
    assert!(!trace.volatile);
    let ((), trace) = record(|| {
        let clock = std::thread::spawn(now);
        clock.join().unwrap();
    });
    assert!(trace.volatile);
}

#[test]
fn a_file_is_executable_when_this_user_may_run_it_as_zsh_asks() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("tool");
    fs::write(&file, "#!/bin/sh\n").unwrap();
    let zsh = |mode: u32| {
        set_mode(&file, mode);
        let test =
            "[[ -x $1 ]] && print -n test; path=(${1:h}); (( $+commands[tool] )) && print -n found";
        let ran = std::process::Command::new("zsh")
            .args(["-fc", test, "zsh"])
            .arg(&file)
            .output()
            .unwrap();
        String::from_utf8(ran.stdout).unwrap()
    };
    for mode in [0o755, 0o700, 0o100, 0o644, 0o011, 0o066, 0o411, 0o000] {
        let runs = zsh(mode) == "testfound";
        assert_eq!(is_executable(&file), runs, "{mode:o}");
    }
    set_mode(&file, 0o755);
    assert!(!is_executable(root.path()));
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(is_executable(&link));
}

#[test]
fn a_directory_is_read_once_for_all_a_compile_asks_of_it_until_something_may_change_it() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_path_buf();
    for name in ["one", "two.zsh", "Three"] {
        fs::write(dir.join(name), "").unwrap();
    }
    let names = |pattern: &str| -> Vec<String> {
        let found = read_dir_matching(&dir, pattern).unwrap();
        let mut names: Vec<String> = found
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let ((), trace) = record(|| {
        assert_eq!(names("one"), ["one"]);
        assert_eq!(names("three"), Vec::<String>::new());
        assert_eq!(names("*.zsh"), ["two.zsh"]);
        assert_eq!(names("*"), ["Three", "one", "two.zsh"]);
        fs::write(dir.join("late.zsh"), "").unwrap();
        assert_eq!(names("*.zsh"), ["two.zsh"]);
        assert_eq!(names("late.zsh"), Vec::<String>::new());

        aside(|| assert_eq!(names("*.zsh"), ["late.zsh", "two.zsh"]));
        assert_eq!(names("late.zsh"), ["late.zsh"]);
        fs::write(dir.join("last.zsh"), "").unwrap();
        assert_eq!(names("last.zsh"), Vec::<String>::new());
        crate::exec::process::output(
            &mut std::process::Command::new("true"),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(names("last.zsh"), ["last.zsh"]);
        fs::remove_file(dir.join("last.zsh")).unwrap();
        wrote(&dir.join("one"), b"");
        assert_eq!(names("last.zsh"), Vec::<String>::new());
        assert!(read_dir_matching(&dir.join("none"), "x").is_err());
    });
    assert!(trace.volatile);

    let kept: Vec<(Question, u64)> = record(|| drop(names("one"))).1.seen.into_iter().collect();
    let again = record(|| {
        drop(names("one"));
        drop(names("two.zsh"));
    });
    let asked = |question: &Question| again.1.seen.get(question).copied();
    assert_eq!(asked(&kept[0].0), Some(kept[0].1));
    assert_eq!(first_changed(&kept), None);
    fs::remove_file(dir.join("one")).unwrap();
    assert_eq!(first_changed(&kept), Some(kept[0].0.clone()));
    assert_eq!(names("one"), Vec::<String>::new());
}
