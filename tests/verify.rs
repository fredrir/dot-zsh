#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

use std::fs;
use std::path::Path;

mod support;

use support::{Bin, Ran, UTILS, executable, tree_pairs};

const RC: &str = r#"# dot-zsh: omit
if [[ -z $DOT_ZSH_SKIP && -r $HOME/.cache/build/zshrc.zsh ]]; then
  source $HOME/.cache/build/zshrc.zsh
  return
fi
source "$CONF/utils.zsh"
add_path "$HOME/bin"
alias ll='ls -l'
setup() {
  local ready=1
  eval "$(init --zsh)"
}
frames() {
  eval "$(init --frames)"
}
setup
source "$CONF/late.zsh"
"#;

const INIT: &str = "#!/bin/sh\ncase $1 in\n  --zsh) printf 'init_fn() { print -r -- initialized }\\ninit_ready=1\\n' ;;\n  --frames) printf 'init_frames=${#funcstack}\\n' ;;\nesac\n";

fn fixture() -> tempfile::TempDir {
    let root = tree_pairs(&[
        (
            "config.toml",
            "output = \".cache/build\"\nambient = [\"HOME\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\nenv = [\"zsh/env.zsh\"]\n\n[defer]\nfiles = [\"zsh/late.zsh\"]\n\n[fold]\ncommands = [\"init --zsh\", \"init --frames\"]\n",
        ),
        (
            "zsh/env.zsh",
            "export CONF=\"$HOME/zsh\"\nexport XDG_CACHE_HOME=\"$HOME/.cache\"\n",
        ),
        ("zsh/rc.zsh", RC),
        ("zsh/utils.zsh", UTILS),
        (
            "zsh/late.zsh",
            "late_fn() { print late }\nbindkey '^Xl' beginning-of-line\nzstyle ':late:*' mode on\n",
        ),
        (".zshenv", "source $HOME/zsh/env.zsh\n"),
        (".zshrc", "source $HOME/zsh/rc.zsh\n"),
    ]);
    fs::create_dir_all(root.path().join("bin")).unwrap();
    executable(&root.path().join("bin/init"), INIT);
    root
}

fn dot_zsh(root: &Path, args: &[&str]) -> Ran {
    in_terminal(root, args, None)
}

fn in_terminal(root: &Path, args: &[&str], terminal: Option<&str>) -> Ran {
    let command = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .args(args)
        .home(root)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env_remove("TERM_PROGRAM");
    match terminal {
        Some(terminal) => command.env("TERM_PROGRAM", terminal).run(),
        None => command.run(),
    }
}

fn built() -> tempfile::TempDir {
    let root = fixture();
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    root
}

fn bundle(root: &Path) -> String {
    fs::read_to_string(root.join(".cache/build/zshrc.zsh")).unwrap()
}

fn append(path: &Path, text: &str) {
    let text = fs::read_to_string(path).unwrap() + text;
    fs::write(path, text).unwrap();
}

#[test]
fn a_bundle_that_rewrites_function_bodies_matches_its_sources() {
    let root = built();
    let text = bundle(root.path());
    assert!(text.contains("__dz_defer_1() {"), "{text}");
    assert!(text.contains("eval \"${__dz"), "{text}");
    assert!(text.contains("  {\ninit_fn() {"), "{text}");
    let verified = dot_zsh(root.path(), &["verify"]);
    assert!(verified.success(), "{verified:?}");
    assert_eq!(verified.stdout, "bundle matches sources\n");
    assert!(verified.stderr.is_empty(), "{}", verified.stderr);
}

#[test]
fn line_hooks_the_startup_defines_run_the_same_through_the_defer_queue() {
    let root = fixture();
    append(
        &root.path().join("zsh/utils.zsh"),
        "zle-line-init() { : init }\nzle-line-finish() { : finish }\nzle -N zle-line-init\nzle -N zle-line-finish\n",
    );
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let verified = dot_zsh(root.path(), &["verify"]);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
}

#[test]
fn a_cache_the_first_shell_fills_is_no_difference() {
    let root = fixture();
    append(
        &root.path().join("zsh/rc.zsh"),
        "mkdir -p $HOME/state\n\
         if [[ -e $HOME/state/fore ]]; then alias fore=filled; else : >$HOME/state/fore; fi\n\
         [[ -e $HOME/state/back ]] && alias back=filled\n\
         { : >$HOME/state/back } &!\n",
    );
    append(
        &root.path().join("zsh/late.zsh"),
        "while [[ ! -e $HOME/state/back ]]; do sleep 0.01; done\n",
    );
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let verified = dot_zsh(root.path(), &["verify"]);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
}

#[test]
fn an_alias_the_build_expands_in_a_function_matches() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "alias ll='ls -l'\n",
        "alias ls='ls -F'\nalias ll='ls -l'\nlsl() { ll \"$@\" }\n",
    );
    fs::write(&rc, text).unwrap();
    assert!(dot_zsh(root.path(), &[]).success());
    assert!(bundle(root.path()).contains("lsl() { ls -F -l \"$@\" }"));
    let verified = dot_zsh(root.path(), &["verify"]);
    assert!(verified.success(), "{verified:?}");
    assert_eq!(verified.stdout, "bundle matches sources\n");
}

#[test]
fn verify_starts_from_a_zdotdir_the_zshenv_sets_without_exporting_it() {
    let home = tree_pairs(&[
        (".zshenv", "ZDOTDIR=$HOME/zdot\n"),
        (
            "zdot/.zshrc",
            "# dot-zsh: omit\nif [[ -z $DOT_ZSH_SKIP && -r ~/.cache/dot-zsh/zshrc.zsh ]]; then\n  source ~/.cache/dot-zsh/zshrc.zsh\n  return\nfi\ngreet() { print -r -- hello }\n",
        ),
    ]);
    let run = |args: &[&str]| {
        Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
            .args(args)
            .home(home.path())
            .env_remove("ZDOTDIR")
            .env("PATH", "/usr/bin:/bin")
            .run()
    };
    let built = run(&[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let verified = run(&["verify"]);
    assert!(verified.success(), "{verified:?}");
    assert_eq!(verified.stdout, "bundle matches sources\n");
}

#[test]
fn base_directories_from_the_login_environment_reach_both_shells() {
    let home = tree_pairs(&[
        (
            ".zshrc",
            "# dot-zsh: omit\nif [[ -z $DOT_ZSH_SKIP && -r ${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/zshrc.zsh ]]; then\n  source ${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/zshrc.zsh\n  return\nfi\nsource ${XDG_DATA_HOME:-$HOME/.local/share}/dot-zsh/helpers.zsh\ngreet() { print -r -- hello }\n",
        ),
        ("xdg/", ""),
    ]);
    let xdg = home.path().join("xdg");
    let run = |args: &[&str]| {
        Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
            .args(args)
            .home(home.path())
            .env("XDG_CACHE_HOME", xdg.join("cache"))
            .env("XDG_DATA_HOME", xdg.join("data"))
            .env("PATH", "/usr/bin:/bin")
            .run()
    };
    let built = run(&[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(xdg.join("cache/dot-zsh/zshrc.zsh").is_file());
    let verified = run(&["verify"]);
    assert!(verified.success(), "{verified:?}");
    assert_eq!(verified.stdout, "bundle matches sources\n");
}

#[test]
fn deferred_code_without_the_shipped_helpers_matches_its_sources() {
    let root = fixture();
    let utils = include_str!("fixtures/utils.zsh");
    fs::write(root.path().join("zsh/utils.zsh"), utils).unwrap();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc)
        .unwrap()
        .replace("add_path \"$HOME/bin\"\n", "path=(\"$HOME/bin\" $path)\n");
    fs::write(&rc, text).unwrap();
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(built.stdout.contains("  1 deferred"), "{built:?}");
    let text = bundle(root.path());
    assert!(
        text.contains("_dot_zsh_defer '__dz_defer_1; unfunction __dz_defer_1'"),
        "{text}"
    );
    assert!(text.contains("\n_dot_zsh_defer() {"), "{text}");
    assert!(!text.contains("\ndefer() {"), "{text}");
    let verified = dot_zsh(root.path(), &["verify"]);
    assert!(verified.success(), "{verified:?}");
    assert_eq!(verified.stdout, "bundle matches sources\n");
}

#[test]
fn an_alias_set_on_one_path_matches_on_both() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "alias ll='ls -l'\n",
        "source \"$CONF/aliases.zsh\"\nlsl() { ll \"$@\" }\n",
    );
    fs::write(&rc, text).unwrap();
    fs::write(
        root.path().join("zsh/aliases.zsh"),
        "[[ $TERM_PROGRAM == vscode ]] && return 0\nalias ll='ls -l'\n",
    )
    .unwrap();
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(bundle(root.path()).contains("\\builtin eval '{ lsl() { ll \"$@\" }\n} always"));
    for terminal in [None, Some("vscode")] {
        let verified = in_terminal(root.path(), &["verify"], terminal);
        assert!(verified.success(), "{terminal:?} {verified:?}");
        assert_eq!(verified.stdout, "bundle matches sources\n");
    }
}

#[test]
fn an_alias_the_build_leaves_in_a_function_is_reported() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "alias ll='ls -l'\n",
        "alias ll='ls -l | cat'\nlsl() { ll \"$@\" }\n",
    );
    fs::write(&rc, text).unwrap();
    let built = dot_zsh(root.path(), &[]);
    assert!(
        built
            .stderr
            .contains("alias ll: value is not one command of plain words; not expanded"),
        "{built:?}"
    );
    let verified = dot_zsh(root.path(), &["verify"]);
    assert_eq!(verified.code(), Some(1), "{verified:?}");
    assert_eq!(
        verified.stdout,
        "functions\n  lsl  bundle: ll \"$@\"  sources: ls -l | cat \"$@\"\n"
    );
}

#[test]
fn json_reports_targets_warnings_and_differences() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "alias ll='ls -l'\n",
        "alias ll='ls -l | cat'\nlsl() { ll \"$@\" }\n",
    );
    fs::write(&rc, text).unwrap();
    let built = dot_zsh(root.path(), &["--json"]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let targets: serde_json::Value = serde_json::from_str(&built.stdout).unwrap();
    let target = &targets[0];
    assert_eq!(target["name"], "zshrc");
    assert_eq!(target["changed"], true);
    assert_eq!(
        target["path"],
        root.path().join(".cache/build/zshrc.zsh").to_str().unwrap()
    );
    assert!(
        target["warnings"][0]
            .as_str()
            .unwrap()
            .contains("alias ll: value is not one command of plain words; not expanded"),
        "{target}"
    );

    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.code(), Some(1), "{verified:?}");
    let report: serde_json::Value = serde_json::from_str(&verified.stdout).unwrap();
    assert_eq!(report["stale"], serde_json::json!([]));
    let difference = &report["differences"][0];
    assert_eq!(difference["table"], "functions");
    assert_eq!(difference["name"], "lsl");
    assert_eq!(
        difference["excerpt"],
        serde_json::json!({ "bundle": "ll \"$@\"", "sources": "ls -l | cat \"$@\"" })
    );
    assert_eq!(report["differences"].as_array().unwrap().len(), 1);
}

#[test]
fn a_cached_command_that_reads_stdin_does_not_hold_up_startup() {
    let root = fixture();
    executable(
        &root.path().join("bin/server"),
        "#!/bin/sh\ncat >/dev/null\nprintf 'server_ready=1\\n'\n",
    );
    append(
        &root.path().join("zsh/rc.zsh"),
        "cached_eval server-completion server --completions zsh\n",
    );
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let verified = dot_zsh(root.path(), &["verify"]);
    assert!(verified.success(), "{verified:?}");
    assert_eq!(verified.stdout, "bundle matches sources\n");
}

#[test]
fn a_stale_bundle_is_reported_and_left_as_built() {
    let root = built();
    let before = bundle(root.path());
    append(
        &root.path().join("zsh/rc.zsh"),
        "alias extra='print extra'\n",
    );
    let verified = dot_zsh(root.path(), &["verify"]);
    assert_eq!(verified.code(), Some(1), "{verified:?}");
    assert!(
        verified.stderr.contains("zshrc.zsh: stale"),
        "{}",
        verified.stderr
    );
    assert!(
        verified.stdout.contains("aliases\n  extra  bundle: (none)"),
        "{}",
        verified.stdout
    );
    assert_eq!(bundle(root.path()), before);
}

#[test]
fn stale_wordcode_stops_verify_before_a_shell_recompiles_it() {
    let root = built();
    let wordcode = root.path().join(".cache/build/zshrc.zsh.zwc");
    let compiled = fs::read(&wordcode).unwrap();
    append(&root.path().join(".cache/build/zshrc.zsh"), "\n");
    let verified = dot_zsh(root.path(), &["verify"]);
    assert!(!verified.success());
    assert!(
        verified.stderr.contains("zshrc.zsh.zwc: stale"),
        "{}",
        verified.stderr
    );
    assert_eq!(fs::read(&wordcode).unwrap(), compiled);
}

#[test]
fn verify_passes_the_listed_variables_and_ignores_the_listed_parameters() {
    let root = fixture();
    append(
        &root.path().join("zsh/rc.zsh"),
        "[[ -n $PASSED_ON ]] && shell_pid=$$\n",
    );
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let verify = || {
        Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
            .arg("--config")
            .arg(root.path().join("config.toml"))
            .arg("verify")
            .home(root.path())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.path().join("bin").display()),
            )
            .env_remove("TERM_PROGRAM")
            .env("PASSED_ON", "1")
            .run()
    };
    let withheld = verify();
    assert_eq!(withheld.stdout, "bundle matches sources\n", "{withheld:?}");

    let config = root.path().join("config.toml");
    append(&config, "\n[verify]\nenv = [\"PASSED_*\"]\n");
    let passed = verify();
    assert_eq!(passed.code(), Some(1), "{passed:?}");
    assert!(
        passed
            .stdout
            .starts_with("parameters\n  shell_pid  bundle: "),
        "{passed:?}"
    );

    append(&config, "ignore = [\"shell_*\"]\n");
    let ignored = verify();
    assert_eq!(ignored.stdout, "bundle matches sources\n", "{ignored:?}");
}

#[test]
fn completion_dumps_stay_in_the_scratch_dir() {
    let root = fixture();
    append(
        &root.path().join("zsh/rc.zsh"),
        "autoload -Uz compinit\ncompinit\nZSH_COMPDUMP=${ZSH_COMPDUMP:-$HOME/.zcompdump-omz}\ncompinit -d $ZSH_COMPDUMP\n\
         compinit -d $HOME/.zcompdump-own-$ZSH_VERSION\ncompinit -i -d $HOME/.zcompdump-own-$ZSH_VERSION\n",
    );
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let verified = dot_zsh(root.path(), &["verify"]);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
    let dumps: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().starts_with(".zcompdump"))
        .collect();
    assert_eq!(dumps, Vec::<std::ffi::OsString>::new());
}

#[test]
fn the_sources_first_start_writes_its_dump_beside_the_bundles() {
    let root = fixture();
    append(
        &root.path().join("zsh/rc.zsh"),
        "print -r -- ${${DOT_ZSH_SKIP:+sources}:-bundle} >>$HOME/starts\n\
         autoload -Uz compinit\ncompinit -d $ZSH_COMPDUMP\n",
    );
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let verified = dot_zsh(root.path(), &["verify"]);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
    let starts = fs::read_to_string(root.path().join("starts")).unwrap();
    let mut starts: Vec<&str> = starts.lines().collect();
    assert_eq!(starts.len(), 4, "{starts:?}");
    starts[..2].sort_unstable();
    assert_eq!(starts, ["bundle", "sources", "bundle", "sources"]);
}

#[test]
fn a_start_that_writes_nothing_is_the_one_compared() {
    let root = fixture();
    append(
        &root.path().join("zsh/rc.zsh"),
        "print -r -- ${${DOT_ZSH_SKIP:+sources}:-bundle} >>$HOME/starts\n",
    );
    let built = dot_zsh(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let verified = dot_zsh(root.path(), &["verify"]);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
    let starts = fs::read_to_string(root.path().join("starts")).unwrap();
    let mut starts: Vec<&str> = starts.lines().collect();
    starts[..2].sort_unstable();
    assert_eq!(starts, ["bundle", "sources", "sources"]);
}

#[test]
fn startup_files_that_read_zdotdir_find_the_users() {
    let root = fixture();
    let zdotdir = root.path().join("zdot");
    fs::create_dir_all(&zdotdir).unwrap();
    fs::rename(root.path().join(".zshrc"), zdotdir.join(".zshrc")).unwrap();
    fs::write(zdotdir.join("aliases.zsh"), "alias zz='print zz'\n").unwrap();
    append(
        &root.path().join("zsh/env.zsh"),
        "export ZDOTDIR=$HOME/zdot\n",
    );
    append(
        &root.path().join("zsh/rc.zsh"),
        "source \"$ZDOTDIR/aliases.zsh\"\n",
    );
    let run = |args: &[&str]| {
        Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
            .arg("--config")
            .arg(root.path().join("config.toml"))
            .args(args)
            .home(root.path())
            .env("ZDOTDIR", &zdotdir)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.path().join("bin").display()),
            )
            .run()
    };
    let built = run(&[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(bundle(root.path()).contains("alias zz='print zz'"));
    let verified = run(&["verify"]);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
}

#[test]
fn a_zshenv_that_sets_zdotdir_starts_both_shells_from_there() {
    let root = built();
    let zdotdir = root.path().join("zdot");
    fs::create_dir_all(&zdotdir).unwrap();
    fs::rename(root.path().join(".zshrc"), zdotdir.join(".zshrc")).unwrap();
    append(&root.path().join(".zshenv"), "export ZDOTDIR=$HOME/zdot\n");
    let verified = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.path().join("config.toml"))
        .arg("verify")
        .home(root.path())
        .env("ZDOTDIR", &zdotdir)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.path().join("bin").display()),
        )
        .env_remove("TERM_PROGRAM")
        .run();
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
}
