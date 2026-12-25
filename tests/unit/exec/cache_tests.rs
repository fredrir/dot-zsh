use std::cell::Cell;
use std::ffi::OsString;
use std::fs;

use super::*;

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(ToString::to_string).collect()
}

fn none() -> Vars {
    Vars::new()
}

fn with_path(path: &str) -> Vars {
    Vars::from([(OsString::from("PATH"), OsString::from(path))])
}

fn lookup(
    cache: &mut Cache,
    key: Option<Key>,
    runs: &Cell<usize>,
    outcome: Result<Outcome, String>,
) -> Result<Outcome, String> {
    cache.get_or_run(key, || {
        runs.set(runs.get() + 1);
        outcome
    })
}

#[test]
fn an_entry_holds_until_the_program_or_its_environment_changes() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("tool");
    fs::write(&program, "one").unwrap();
    let path = "/usr/bin";
    let argv = argv(&["tool", "--completions", "zsh"]);
    let file = dir.path().join(FILE);
    let runs = Cell::new(0);

    let mut cache = Cache::load(file.clone());
    let key = || Key::new(&argv, &program, &with_path(path));
    assert_eq!(
        lookup(&mut cache, key(), &runs, Ok(Ok("out".into()))),
        Ok(Ok("out".into()))
    );
    assert!(cache.save().unwrap());

    let mut cache = Cache::load(file.clone());
    assert_eq!(
        lookup(&mut cache, key(), &runs, Ok(Ok("other".into()))),
        Ok(Ok("out".into()))
    );
    assert_eq!(runs.get(), 1);
    assert!(!cache.save().unwrap());

    let other_path = "/bin";
    let moved = Key::new(&argv, &program, &with_path(other_path));
    assert_eq!(
        lookup(&mut cache, moved, &runs, Ok(Ok("moved".into()))),
        Ok(Ok("moved".into()))
    );
    let mut env = with_path(path);
    env.insert("LANG".into(), "C".into());
    let relocalized = Key::new(&argv, &program, &env);
    assert_eq!(
        lookup(&mut cache, relocalized, &runs, Ok(Ok("C".into()))),
        Ok(Ok("C".into()))
    );
    fs::write(&program, "two!").unwrap();
    assert_eq!(
        lookup(&mut cache, key(), &runs, Ok(Ok("new".into()))),
        Ok(Ok("new".into()))
    );
    assert_eq!(runs.get(), 4);
}

#[test]
fn a_symlinked_program_is_keyed_by_its_target() {
    let dir = tempfile::tempdir().unwrap();
    let (old, new, link) = (
        dir.path().join("old"),
        dir.path().join("new"),
        dir.path().join("tool"),
    );
    fs::write(&old, "same").unwrap();
    fs::write(&new, "same").unwrap();
    let time = fs::metadata(&old).unwrap().modified().unwrap();
    fs::File::options()
        .write(true)
        .open(&new)
        .unwrap()
        .set_modified(time)
        .unwrap();
    std::os::unix::fs::symlink(&old, &link).unwrap();
    let argv = argv(&["tool"]);
    let before = Key::new(&argv, &link, &none()).unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&new, &link).unwrap();
    assert_ne!(Key::new(&argv, &link, &none()).unwrap(), before);
}

#[test]
fn a_script_holds_until_its_checkout_moves_to_another_commit() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().join("homebrew");
    let branch = checkout.join(".git/refs/heads/main");
    fs::create_dir_all(branch.parent().unwrap()).unwrap();
    fs::create_dir_all(checkout.join("bin")).unwrap();
    fs::write(checkout.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(&branch, "abc\n").unwrap();
    let (script, binary) = (checkout.join("bin/brew"), checkout.join("bin/tool"));
    fs::write(&script, "#!/bin/bash\n").unwrap();
    fs::write(&binary, "\u{7f}ELF").unwrap();
    let argv = argv(&["brew", "shellenv", "zsh"]);
    let file = dir.path().join(FILE);
    let runs = Cell::new(0);
    let key = || Key::new(&argv, &script, &none());

    let mut cache = Cache::load(file.clone());
    lookup(&mut cache, key(), &runs, Ok(Ok("old".into())))
        .unwrap()
        .unwrap();
    assert!(cache.save().unwrap());
    let binary_key = Key::new(&argv, &binary, &none()).unwrap();

    let mut cache = Cache::load(file.clone());
    assert_eq!(
        lookup(&mut cache, key(), &runs, Ok(Ok("other".into()))),
        Ok(Ok("old".into()))
    );
    fs::write(&branch, "def\n").unwrap();
    assert_eq!(
        lookup(&mut cache, key(), &runs, Ok(Ok("new".into()))),
        Ok(Ok("new".into()))
    );
    assert_eq!(runs.get(), 2);
    assert_eq!(Key::new(&argv, &binary, &none()), Some(binary_key));
}

#[test]
fn a_script_without_a_readable_commit_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("bin/tool");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, "#!/bin/sh\n").unwrap();
    let argv = argv(&["tool"]);
    assert_eq!(Key::new(&argv, &script, &none()), None);

    fs::create_dir_all(dir.path().join(".git")).unwrap();
    assert_eq!(Key::new(&argv, &script, &none()), None);

    fs::write(dir.path().join("bin/.git"), "gitdir: /elsewhere\n").unwrap();
    fs::write(dir.path().join(".git/HEAD"), "abc\n").unwrap();
    assert_eq!(Key::new(&argv, &script, &none()), None);
}

#[test]
fn failures_are_kept_unless_worth_retrying() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("tool");
    fs::write(&program, "").unwrap();
    let mut cache = Cache::load(dir.path().join(FILE));
    let runs = Cell::new(0);
    let failed = || Key::new(&argv(&["tool", "a"]), &program, &none());
    let timed_out = || Key::new(&argv(&["tool", "b"]), &program, &none());
    for _ in 0..2 {
        assert_eq!(
            lookup(&mut cache, failed(), &runs, Ok(Err("exit 2".into()))),
            Ok(Err("exit 2".into()))
        );
        assert_eq!(
            lookup(&mut cache, timed_out(), &runs, Err("timed out".into())),
            Err("timed out".into())
        );
    }
    assert_eq!(runs.get(), 3);
}

#[test]
fn only_the_entries_a_build_used_are_saved() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("tool");
    fs::write(&program, "").unwrap();
    let file = dir.path().join(FILE);
    let runs = Cell::new(0);
    let key = |arg: &str| Key::new(&argv(&["tool", arg]), &program, &none());

    let mut cache = Cache::load(file.clone());
    lookup(&mut cache, key("a"), &runs, Ok(Ok("a".into())))
        .unwrap()
        .unwrap();
    lookup(&mut cache, key("b"), &runs, Ok(Ok("b".into())))
        .unwrap()
        .unwrap();
    assert!(cache.save().unwrap());

    let mut cache = Cache::load(file.clone());
    lookup(&mut cache, key("a"), &runs, Ok(Ok("x".into())))
        .unwrap()
        .unwrap();
    assert!(cache.save().unwrap());

    let mut cache = Cache::load(file.clone());
    assert_eq!(
        lookup(&mut cache, key("b"), &runs, Ok(Ok("b2".into()))),
        Ok(Ok("b2".into()))
    );
    assert_eq!(runs.get(), 3);

    fs::write(&file, "not json").unwrap();
    let mut cache = Cache::load(file);
    assert_eq!(
        lookup(&mut cache, key("a"), &runs, Ok(Ok("a2".into()))),
        Ok(Ok("a2".into()))
    );
}

#[test]
fn a_command_sees_only_the_given_environment() {
    let program = PathBuf::from("/bin/sh");
    let mut env = with_path("/nowhere");
    env.insert("FOO".into(), "bar".into());
    let printed = run(
        &argv(&["sh", "-c", "printf %s \"$PATH $FOO ${HOME-unset}\""]),
        &program,
        &env,
        Duration::from_secs(5),
    );
    assert_eq!(
        printed.map_err(|error| error.to_string()),
        Ok(Ok("/nowhere bar unset".into()))
    );
    let failed = run(
        &argv(&["sh", "-c", "exit 3"]),
        &program,
        &none(),
        Duration::from_secs(5),
    );
    assert!(
        matches!(failed, Ok(Err(ref error)) if error.starts_with("sh -c exit 3: ")),
        "{failed:?}"
    );
}

#[test]
fn a_command_ended_by_a_signal_or_by_the_shell_that_could_not_run_it_is_not_kept() {
    let program = PathBuf::from("/bin/sh");
    let ran = |script: &str| {
        let argv = argv(&["sh", "-c", script]);
        run(&argv, &program, &none(), Duration::from_secs(5))
    };
    assert!(matches!(ran("exit 127"), Ok(Err(_))));
    for unfinished in ["exit 128", "exit 130", "kill -TERM $$", "kill -KILL $$"] {
        let ended = ran(unfinished).map_err(|error| error.to_string());
        let named = ended
            .as_ref()
            .is_err_and(|error| error.contains(": ended by "));
        assert!(named, "{unfinished}: {ended:?}");
    }
}

#[test]
fn output_the_build_cannot_hold_is_told_from_a_command_that_failed() {
    let program = PathBuf::from("/bin/sh");
    let ran = |script: &str| {
        let argv = argv(&["sh", "-c", script]);
        let outcome = run(&argv, &program, &none(), Duration::from_secs(20));
        outcome.map_err(|error| error.to_string()).unwrap()
    };
    let latin = ran(r"printf 'caf\351\n'").unwrap_err();
    assert_eq!(unheld(&latin), Some("output not UTF-8"), "{latin}");
    let large = ran("head -c 1048577 /dev/zero | tr '\\0' x").unwrap_err();
    assert_eq!(unheld(&large), Some("output too large"), "{large}");
    assert!(ran("head -c 1048576 /dev/zero | tr '\\0' x").is_ok());
    let failed = ran("echo 'x: output too large'; exit 3").unwrap_err();
    assert_eq!(unheld(&failed), None, "{failed}");
    assert_eq!(unheld("output too large"), None);
}
