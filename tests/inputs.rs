#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use support::{Bin, Ran, executable, tree_pairs};

const RC: &str = "source $CONF/part.zsh
for file in $CONF/parts/*.zsh; do
  source $file
done
(( $+commands[tool] )) && tool_found=1
tool_path=${commands[tool]:A}
[[ -d $CONF/dir ]] && has_dir=1
eval \"$(tool init)\"
greet() { print -r -- hello }
";

const MARK: u64 = 4242;

fn home() -> tempfile::TempDir {
    tree_pairs(&[
        ("zdot/.zshrc", RC),
        ("zdot/.zshenv", "export CONF=$HOME/conf\n"),
        ("conf/part.zsh", "part=one\n"),
        ("conf/parts/a.zsh", "a=1\n"),
        ("bin/", ""),
        ("empty/", ""),
    ])
}

fn dot_zsh(home: &Path) -> Bin {
    let path = format!("{}:/usr/bin:/bin", home.join("bin").display());
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .home(home)
        .env("ZDOTDIR", home.join("zdot"))
        .env("PATH", path)
}

fn build(home: &Path) -> Ran {
    let ran = dot_zsh(home).run();
    assert!(ran.success(), "{ran:?}");
    ran
}

fn output(home: &Path) -> PathBuf {
    home.join(".cache/dot-zsh")
}

fn record(home: &Path) -> PathBuf {
    output(home).join("inputs.json")
}

fn bundle(home: &Path) -> String {
    fs::read_to_string(output(home).join("zshrc.zsh")).unwrap()
}

/// Builds until a record is left, then changes the count it would print, so
/// that a build which prints the count answered from the record.
fn marked() -> tempfile::TempDir {
    let home = home();
    build(home.path());
    build(home.path());
    mark(home.path());
    home
}

fn mark(home: &Path) {
    let file = record(home);
    let mut record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    record["built"][0]["inlined"] = MARK.into();
    fs::write(&file, record.to_string()).unwrap();
}

fn from_record(ran: &Ran) -> bool {
    ran.stdout.contains(&format!("{MARK} inlined")) || ran.stdout.contains(&format!(":{MARK},"))
}

fn shown(ran: &Ran) -> (Option<i32>, &str, &str) {
    (ran.code(), &ran.stdout, &ran.stderr)
}

#[test]
fn a_build_with_nothing_changed_answers_from_its_record() {
    let home = marked();
    for arguments in [&[][..], &["--dry-run"], &["--json"], &["-n", "--json"]] {
        let ran = dot_zsh(home.path()).args(arguments).run();
        assert!(ran.success() && from_record(&ran), "{arguments:?} {ran:?}");
    }
}

#[test]
fn the_record_prints_what_reading_the_sources_prints() {
    let home = home();
    build(home.path());
    build(home.path());
    for arguments in [&[][..], &["--dry-run"], &["--json"]] {
        let recorded = dot_zsh(home.path()).args(arguments).run();
        fs::remove_file(record(home.path())).unwrap();
        let read = dot_zsh(home.path()).args(arguments).run();
        let all = format!("{}{}", read.stdout, read.stderr);
        assert!(all.contains("eval: output unknown"), "{read:?}");
        assert!(all.contains("  current  ") || all.contains("\"changed\":false"));
        assert_eq!(shown(&recorded), shown(&read), "{arguments:?}");
        build(home.path());
        assert!(record(home.path()).exists());
    }
}

#[test]
fn the_build_after_one_that_changed_something_answers_from_the_record() {
    let home = marked();
    fs::write(home.path().join("conf/part.zsh"), "part=two\n").unwrap();
    let changed = build(home.path());
    assert!(
        changed.stdout.contains("  updated  2 inlined"),
        "{changed:?}"
    );
    assert!(bundle(home.path()).contains("part=two\n"));
    mark(home.path());
    let again = build(home.path());
    assert!(
        from_record(&again) && again.stdout.contains("  current  "),
        "{again:?}"
    );
    assert_eq!(again.stderr, changed.stderr);
}

type Change = fn(&Path);

const SOURCES: &[(&str, Change)] = &[
    ("a source edited in place, its timestamp kept", |home| {
        let part = home.join("conf/part.zsh");
        let modified = fs::metadata(&part).unwrap().modified().unwrap();
        fs::write(&part, "part=two\n").unwrap();
        let file = fs::File::options().write(true).open(&part).unwrap();
        file.set_modified(modified).unwrap();
    }),
    ("a file the glob now matches", |home| {
        fs::write(home.join("conf/parts/b.zsh"), "b=1\n").unwrap();
    }),
    ("a file the glob no longer matches", |home| {
        fs::remove_file(home.join("conf/parts/a.zsh")).unwrap();
    }),
    ("a command that appeared on the path", |home| {
        executable(&home.join("bin/tool"), "#!/bin/sh\n");
    }),
    ("a file by a command's name that is no program", |home| {
        fs::write(home.join("bin/tool"), "").unwrap();
    }),
    ("a directory a test asks about", |home| {
        fs::create_dir(home.join("conf/dir")).unwrap();
    }),
    ("the startup file that sets a variable", |home| {
        fs::create_dir_all(home.join("other/parts")).unwrap();
        fs::write(home.join("other/part.zsh"), "part=other\n").unwrap();
        fs::write(home.join("zdot/.zshenv"), "export CONF=$HOME/other\n").unwrap();
    }),
    ("a startup file zsh reads first", |home| {
        fs::write(home.join(".zshenv"), "export CONF=$HOME/conf\n").unwrap();
    }),
    ("a config where there was none", |home| {
        let config = home.join(".config/dot-zsh/config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(config, "").unwrap();
    }),
];

#[test]
fn a_change_to_anything_the_build_read_sends_it_back_to_the_sources() {
    for (what, change) in SOURCES {
        let home = marked();
        change(home.path());
        let dry = dot_zsh(home.path()).arg("--dry-run").run();
        assert!(dry.success() && !from_record(&dry), "{what}: {dry:?}");
        let built = build(home.path());
        assert!(!from_record(&built), "{what}: {built:?}");
        let again = build(home.path());
        assert!(again.stdout.contains("  current  "), "{what}: {again:?}");
    }
}

#[test]
fn a_file_touched_and_left_as_it_was_does_not() {
    let home = marked();
    fs::write(home.path().join("conf/part.zsh"), "part=one\n").unwrap();
    fs::write(home.path().join("conf/parts/a.txt"), "").unwrap();
    fs::write(home.path().join("conf/unrelated"), "").unwrap();
    let ran = build(home.path());
    assert!(from_record(&ran), "{ran:?}");
}

#[test]
fn a_change_to_the_environment_the_build_read_sends_it_back_to_the_sources() {
    let home = marked();
    let path = format!(
        "{}:{}:/usr/bin:/bin",
        home.path().join("bin").display(),
        home.path().join("empty").display()
    );
    let changes: [(&str, &str); 3] = [("PATH", &path), ("LANG", "C"), ("LC_ALL", "C")];
    for (name, value) in changes {
        let ran = dot_zsh(home.path()).env(name, value).arg("-n").run();
        assert!(ran.success() && !from_record(&ran), "{name}: {ran:?}");
    }
    let unread = dot_zsh(home.path()).env("EDITOR", "vi").arg("-n").run();
    assert!(from_record(&unread), "{unread:?}");
}

const OUTPUTS: &[(&str, Change)] = &[
    ("the bundle edited", |output| {
        let bundle = output.join("zshrc.zsh");
        let text = fs::read_to_string(&bundle).unwrap();
        fs::write(bundle, text.replace("part=one", "part=two")).unwrap();
    }),
    ("the bundle removed", |output| {
        fs::remove_file(output.join("zshrc.zsh")).unwrap();
    }),
    ("the wordcode removed", |output| {
        fs::remove_file(output.join("zshrc.zsh.zwc")).unwrap();
    }),
    ("the wordcode older than the bundle", |output| {
        let bundle = output.join("zshrc.zsh");
        let text = fs::read_to_string(&bundle).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        fs::write(&bundle, text).unwrap();
        let file = fs::File::options().write(true).open(&bundle).unwrap();
        file.set_modified(later).unwrap();
    }),
    ("the origins removed", |output| {
        fs::remove_file(output.join("zshrc.origins")).unwrap();
    }),
    ("a guard left from another build", |output| {
        fs::write(output.join("zshrc.rcs.zsh"), "setopt no_global_rcs\n").unwrap();
    }),
    ("the command cache removed", |output| {
        fs::remove_file(output.join("commands.json")).unwrap();
    }),
    ("the helpers file edited", |output| {
        let helpers = output.join("../../.local/share/dot-zsh/helpers.zsh");
        fs::write(helpers, "").unwrap();
    }),
];

#[test]
fn an_output_that_is_not_as_the_build_left_it_is_built_again() {
    for (what, change) in OUTPUTS {
        let home = marked();
        let helpers = home.path().join(".local/share/dot-zsh/helpers.zsh");
        let kept = (bundle(home.path()), fs::read(&helpers).unwrap());
        change(&output(home.path()));
        let dry = dot_zsh(home.path()).arg("--dry-run").run();
        assert!(dry.success() && !from_record(&dry), "{what}: {dry:?}");
        let built = build(home.path());
        assert!(!from_record(&built), "{what}: {built:?}");
        assert_eq!(bundle(home.path()), kept.0, "{what}");
        assert_eq!(fs::read(&helpers).unwrap(), kept.1, "{what}");
        for name in ["zshrc.zsh.zwc", "zshrc.origins", "commands.json"] {
            assert!(output(home.path()).join(name).is_file(), "{what}: {name}");
        }
        assert!(
            !output(home.path()).join("zshrc.rcs.zsh").exists(),
            "{what}"
        );
    }
}

// a dump as `compinit` writes it and the stamp a guarded call leaves beside it
fn dump(home: &Path, functions: &[&str]) -> (PathBuf, PathBuf) {
    let (dump, stamp) = (home.join("cache/dump"), home.join("cache/dump.fpath"));
    let searched = home.join("functions");
    let text = format!(
        "#files: {}\tversion: 5.9\n\nautoload -Uz {}\n",
        functions.len(),
        functions.join(" ")
    );
    fs::write(&dump, text).unwrap();
    let text = format!(
        "1\n5.9 ask 501 501 20 me host\n'' 0\n{}\n\n\n\n\n\n\n\n{}\n\n\n\n1-1\n\nend\n",
        searched.display(),
        functions.len()
    );
    fs::write(&stamp, text).unwrap();
    (dump, stamp)
}

#[test]
fn a_completion_dump_that_went_stale_sends_the_build_back_to_the_sources() {
    let home = home();
    let rc = format!("compinit -d $HOME/cache/dump\n{RC}");
    fs::write(home.path().join("zdot/.zshrc"), rc).unwrap();
    fs::create_dir(home.path().join("cache")).unwrap();
    fs::create_dir(home.path().join("functions")).unwrap();
    fs::write(home.path().join("functions/_a"), "#compdef a\n").unwrap();
    let (dump, stamp) = dump(home.path(), &["_a"]);
    build(home.path());
    build(home.path());
    mark(home.path());
    assert!(from_record(&build(home.path())));

    fs::write(home.path().join("functions/_b"), "#compdef b\n").unwrap();
    let stale = build(home.path());
    let refreshed = format!("{}  completion dump refreshed\n", dump.display());
    assert!(
        !from_record(&stale) && stale.stdout.ends_with(&refreshed),
        "{stale:?}"
    );
    assert!(!dump.exists() && !stamp.exists());
    mark(home.path());
    assert!(from_record(&build(home.path())));

    self::dump(home.path(), &["_a", "_b"]);
    let stamped = build(home.path());
    assert!(
        !from_record(&stamped) && !stamped.stdout.contains("refreshed"),
        "{stamped:?}"
    );
    assert!(dump.is_file() && stamp.is_file());
    mark(home.path());
    assert!(from_record(&build(home.path())));

    self::dump(home.path(), &["_a", "_gone"]);
    let renamed = build(home.path());
    assert!(
        !from_record(&renamed) && renamed.stdout.ends_with(&refreshed),
        "{renamed:?}"
    );
}

#[test]
fn a_dry_run_leaves_the_record_as_it_found_it() {
    let home = home();
    let dry = dot_zsh(home.path()).arg("--dry-run").run();
    assert!(dry.stdout.contains("  would update  "), "{dry:?}");
    assert!(!output(home.path()).exists());

    build(home.path());
    build(home.path());
    let before = fs::read(record(home.path())).unwrap();
    fs::write(home.path().join("conf/part.zsh"), "part=two\n").unwrap();
    for _ in 0..2 {
        let dry = dot_zsh(home.path()).arg("--dry-run").run();
        assert!(dry.stdout.contains("  would update  "), "{dry:?}");
        assert_eq!(fs::read(record(home.path())).unwrap(), before);
    }
}

#[test]
fn a_build_that_fails_leaves_no_record() {
    use std::os::unix::fs::PermissionsExt;
    let home = marked();
    let rc = home.path().join("zdot/.zshrc");
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o000)).unwrap();
    let failed = dot_zsh(home.path()).run();
    assert!(!failed.success(), "{failed:?}");
    assert!(
        failed.stderr.contains("read: Permission denied"),
        "{failed:?}"
    );
    assert!(!record(home.path()).exists());

    fs::set_permissions(&rc, fs::Permissions::from_mode(0o644)).unwrap();
    let built = build(home.path());
    assert!(built.stdout.contains("  current  "), "{built:?}");
    assert!(record(home.path()).exists());
}

#[test]
fn a_record_that_cannot_be_written_or_removed_fails_no_build() {
    use std::os::unix::fs::PermissionsExt;
    let home = marked();
    let read_only = |ran: fn(&Path) -> Ran| {
        let output = output(home.path());
        fs::set_permissions(&output, fs::Permissions::from_mode(0o500)).unwrap();
        let ran = ran(home.path());
        fs::set_permissions(&output, fs::Permissions::from_mode(0o700)).unwrap();
        ran
    };
    fs::write(home.path().join("conf/unrelated"), "").unwrap();
    assert!(from_record(&read_only(build)));

    let kept = read_only(|home| {
        let path = format!(
            "{}:{}:/usr/bin:/bin",
            home.join("bin").display(),
            home.join("empty").display()
        );
        dot_zsh(home).env("PATH", path).run()
    });
    assert!(kept.success() && !from_record(&kept), "{kept:?}");
    assert!(kept.stdout.contains("  current  "), "{kept:?}");
    assert!(from_record(&build(home.path())));

    fs::remove_file(record(home.path())).unwrap();
    let unwritten = read_only(build);
    assert!(unwritten.stdout.contains("  current  "), "{unwritten:?}");
    assert!(!record(home.path()).exists());
}

#[test]
fn a_build_that_ran_a_command_its_cache_does_not_keep_leaves_no_record() {
    let home = tree_pairs(&[
        ("zdot/.zshrc", "export ATUIN_SESSION=$(atuin uuid)\n"),
        ("bin/", ""),
    ]);
    executable(
        &home.path().join("bin/atuin"),
        "#!/bin/sh\necho run >> \"$HOME/log\"\necho not-an-id\n",
    );
    for runs in 1..=3 {
        let built = build(home.path());
        assert!(
            built.stderr.contains("atuin uuid: unexpected output"),
            "{built:?}"
        );
        assert!(!record(home.path()).exists());
        let log = fs::read_to_string(home.path().join("log")).unwrap();
        assert_eq!(log.lines().count(), runs);
    }
}

#[test]
fn a_command_only_the_startup_directory_is_read_through_is_kept_like_any_other() {
    let home = home();
    let said = home.path().join("said");
    std::os::unix::fs::symlink("/bin/cat", home.path().join("bin/tool")).unwrap();
    let names = |dir: &str| format!("export ZDOTDIR={}\n", home.path().join(dir).display());
    fs::write(&said, names("zdot")).unwrap();
    let zshenv = format!("eval \"$(tool {})\"\n", said.display());
    fs::write(home.path().join(".zshenv"), zshenv).unwrap();
    let config = format!(
        "[fold]\ncommands = [\"tool {}\"]\n\n[[target]]\nname = \"zshrc\"\nenv = []\n",
        said.display()
    );
    fs::create_dir_all(home.path().join(".config/dot-zsh")).unwrap();
    fs::write(home.path().join(".config/dot-zsh/config.toml"), config).unwrap();
    let build = || {
        let ran = dot_zsh(home.path()).env_remove("ZDOTDIR").run();
        assert!(ran.success(), "{ran:?}");
        ran
    };
    build();
    build();
    let kept = fs::read_to_string(output(home.path()).join("commands.json")).unwrap();
    assert!(kept.contains(said.to_str().unwrap()), "{kept}");
    mark(home.path());
    assert!(from_record(&build()));

    fs::create_dir(home.path().join("other")).unwrap();
    fs::write(home.path().join("other/.zshrc"), "other=1\n").unwrap();
    fs::write(&said, names("other")).unwrap();
    let recorded = build();
    fs::remove_file(record(home.path())).unwrap();
    let read = build();
    assert!(
        from_record(&recorded) && read.stdout.contains("  current  "),
        "{read:?}"
    );
    let bundle = bundle(home.path());
    assert!(
        bundle.contains("greet()") && !bundle.contains("other=1"),
        "{bundle}"
    );
}

/// A zsh that leaves current wordcode in place and then says it failed, as
/// when a shell compiles the bundle while a build's own compile fails.
const HALF_FAILING_ZSH: &str = "#!/bin/sh
case $2 in
zcompile*)
  /bin/zsh -fc 'zcompile -U -- \"$1\" \"$2\"' zsh \"$5.zwc\" \"$5\"
  echo 'no wordcode today' >&2
  exit 1 ;;
esac
exec /bin/zsh \"$@\"
";

#[test]
fn a_note_the_check_after_the_writes_does_not_repeat_leaves_no_record() {
    let home = home();
    let zsh = home.path().join("bin/zsh");
    executable(&zsh, HALF_FAILING_ZSH);
    fs::create_dir(home.path().join("bin/.git")).unwrap();
    let commit = "0123456789abcdef0123456789abcdef01234567\n";
    fs::write(home.path().join("bin/.git/HEAD"), commit).unwrap();
    let build = || {
        let ran = dot_zsh(home.path()).env("SHELL", &zsh).run();
        assert!(ran.success(), "{ran:?}");
        ran
    };
    build();
    build();
    assert!(record(home.path()).is_file());

    fs::write(home.path().join("conf/part.zsh"), "part=two\n").unwrap();
    let noted = build();
    assert!(noted.stderr.contains("no wordcode today"), "{noted:?}");
    assert!(!record(home.path()).exists());
    let read = build();
    assert!(read.stdout.contains("  current  "), "{read:?}");
    assert!(!read.stderr.contains("no wordcode today"), "{read:?}");
    assert!(record(home.path()).is_file());
    assert_eq!(shown(&build()), shown(&read));
}

#[test]
fn a_config_named_from_another_directory_is_not_the_one_recorded() {
    let home = home();
    let config = "output = \"~/out\"\n[[target]]\nsource = \"~/zdot/.zshrc\"\n";
    for dir in ["one", "two"] {
        fs::create_dir(home.path().join(dir)).unwrap();
        fs::write(home.path().join(dir).join("config.toml"), config).unwrap();
    }
    fs::write(home.path().join("two/config.toml"), format!("{config}\n")).unwrap();
    let run = |dir: &str| {
        dot_zsh(home.path())
            .args(["--config", "config.toml"])
            .current_dir(home.path().join(dir))
            .run()
    };
    assert!(run("one").success());
    assert!(run("one").success());
    let file = home.path().join("out/inputs.json");
    let mut record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    record["built"][0]["inlined"] = MARK.into();
    fs::write(&file, record.to_string()).unwrap();
    assert!(from_record(&run("one")));
    let other = run("two");
    assert!(other.success() && !from_record(&other), "{other:?}");
}

#[test]
fn a_compile_that_fails_after_taking_an_answer_for_granted_runs_no_command_twice() {
    let home = tree_pairs(&[
        (
            "zdot/.zshrc",
            "alias ll='ls -l'\nlist() { ll }\neval \"$(tool init)\"\nalias twice=once\ntwice() { : }\n",
        ),
        (
            ".config/dot-zsh/config.toml",
            "[fold]\ncommands = [\"tool init\"]\n",
        ),
        ("bin/", ""),
    ]);
    executable(
        &home.path().join("bin/tool"),
        "#!/bin/sh\necho run >> \"$HOME/log\"\necho ran=1\n",
    );
    let failed = dot_zsh(home.path()).run();
    assert!(!failed.success(), "{failed:?}");
    assert!(
        failed.stderr.contains("twice: alias redefined as function"),
        "{failed:?}"
    );
    let log = fs::read_to_string(home.path().join("log")).unwrap();
    assert_eq!(log.lines().count(), 1, "{failed:?}");
}

#[test]
fn a_build_whose_bundle_zsh_cannot_parse_leaves_no_record() {
    let home = home();
    build(home.path());
    build(home.path());
    assert!(record(home.path()).exists());
    let kept = bundle(home.path());
    let part = home.path().join("conf/part.zsh");
    fs::write(&part, "part=two\nbroken=1 &\n").unwrap();
    for _ in 0..2 {
        let failed = dot_zsh(home.path()).run();
        assert!(!failed.success(), "{failed:?}");
        let told = "zsh cannot parse the bundle near `&': broken=1 &";
        assert!(failed.stderr.contains(told), "{failed:?}");
        assert!(!record(home.path()).exists());
        assert_eq!(bundle(home.path()), kept);
    }
    fs::write(&part, "part=two\n").unwrap();
    assert!(build(home.path()).stdout.contains("  updated  "));
    build(home.path());
    assert!(record(home.path()).exists());
}

#[test]
fn a_completion_job_run_beside_the_compile_still_leaves_a_record() {
    let home = home();
    let job = "ZSH_CACHE_DIR=$HOME/cache\n() {\n  print -r -- ran >> $HOME/jobs.log\n  \
               print -r -- '#compdef env' >| \"$ZSH_CACHE_DIR/completions/_env\"\n} &|\n";
    fs::write(home.path().join("conf/part.zsh"), job).unwrap();
    build(home.path());
    build(home.path());
    assert!(record(home.path()).is_file());
    let ran = || fs::read_to_string(home.path().join("jobs.log")).unwrap();
    assert_eq!(ran(), "ran\n");

    fs::remove_file(output(home.path()).join("commands.json")).unwrap();
    let again = build(home.path());
    assert!(again.stdout.contains("  current  "), "{again:?}");
    assert_eq!(ran(), "ran\nran\n");
    assert!(record(home.path()).is_file());
}
