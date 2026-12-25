//! Configs an independent pass found where the bundle and the sources part.
//! Each test states what zsh does and fails until the build agrees.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

use std::fs;
use std::path::Path;

mod support;

use support::{Bin, Ran, executable, tree_pairs};

const HELPERS: &str = "has_cmd() { (($+commands[$1])); }\n";

fn fixture(part: &str) -> tempfile::TempDir {
    let root = tree_pairs(&[
        (
            "config.toml",
            "output = \".cache/build\"\nambient = [\"HOME\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\nenv = [\"zsh/env.zsh\"]\n",
        ),
        ("zsh/env.zsh", "export CONF=\"$HOME/zsh\"\n"),
        (
            "zsh/rc.zsh",
            "# dot-zsh: omit\nif [[ -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.zsh ]]; then\n  source $HOME/.cache/build/zshrc.zsh\n  return\nfi\nsource \"$CONF/utils.zsh\"\npath=($HOME/bin $path)\nsource \"$CONF/parts/50-case.zsh\"\nsource \"$CONF/parts/60-later.zsh\"\n",
        ),
        ("zsh/utils.zsh", HELPERS),
        ("zsh/parts/50-case.zsh", part),
        (
            "zsh/parts/60-later.zsh",
            "dir=${dir:-$HOME/b}\nsource $dir/x.zsh\n",
        ),
        ("a/x.zsh", "which=a\n"),
        ("b/x.zsh", "which=b\n"),
    ]);
    fs::create_dir_all(root.path().join("bin")).unwrap();
    executable(&root.path().join("bin/probe"), "#!/bin/sh\n");
    root
}

fn path(root: &Path) -> String {
    format!("{}:/usr/bin:/bin", root.join("bin").display())
}

fn build(root: &Path) -> Ran {
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .home(root)
        .env("PATH", path(root))
        .run()
}

fn shell(root: &Path, bundle: bool, script: &str, extra: &[(&str, &str)]) -> Ran {
    let mut command = Bin::new("zsh")
        .args([
            "-fc",
            &format!("source zsh/env.zsh; source zsh/rc.zsh; {script}"),
        ])
        .current_dir(root)
        .home(root)
        .env("PATH", path(root));
    if !bundle {
        command = command.env("NO_BUNDLE", "1");
    }
    for (name, value) in extra {
        command = command.env(name, value);
    }
    command.run()
}

/// Builds `part` and tells what the bundle and the sources report.
fn both(part: &str, report: &str, extra: &[(&str, &str)]) -> (String, String) {
    let root = fixture(part);
    let built = build(root.path());
    assert!(built.success(), "{part}: {built:?}");
    let bundle = shell(root.path(), true, report, extra);
    let sources = shell(root.path(), false, report, extra);
    (bundle.stdout, sources.stdout)
}

const WHICH: &str = r#"print -r -- "which=$which""#;

// perf/startup only: main compiles `source $dir/x.zsh` for the file the
// function's presence picks. A file that may stop early, at a `return` behind a
// test the build cannot decide or at a word zsh may refuse, now joins the state
// there with the state at its end, and the join takes a function one side
// lacks as known absent (src/eval/state.rs, merge_functions).
#[test]
fn a_function_defined_after_a_place_its_file_may_stop_at_may_be_defined() {
    let later = "if (( $+functions[greet] )); then\n  dir=$HOME/a\nelse\n  dir=$HOME/b\nfi\nsource $dir/x.zsh\n";
    let stops = ["[[ -n $UNKNOWN ]] && return", ": $CONF/parts/$UNKNOWN*.zsh"];
    let picked: Vec<(String, String)> = stops
        .iter()
        .map(|stop| {
            let root = fixture(&format!("{stop}\ngreet() {{ print hello }}\n"));
            fs::write(root.path().join("zsh/parts/60-later.zsh"), later).unwrap();
            assert!(build(root.path()).success());
            let bundle = shell(root.path(), true, WHICH, &[]).stdout;
            let sources = shell(root.path(), false, WHICH, &[]).stdout;
            assert_eq!(sources, "which=a\n", "{stop}");
            (bundle, sources)
        })
        .collect();
    let bundles: Vec<&str> = picked.iter().map(|(bundle, _)| bundle.as_str()).collect();
    assert_eq!(bundles, ["which=a\n", "which=a\n"], "{stops:?}");
}

// main has this one too: the same join, reached by an `if` the build cannot decide.
#[test]
fn a_function_defined_on_one_path_may_be_defined() {
    let part = "if [[ -n $UNKNOWN ]]; then\n  greet() { print hello }\nfi\n\
                if (( $+functions[greet] )); then\n  dir=$HOME/a\nelse\n  dir=$HOME/b\nfi\n";
    let (bundle, sources) = both(part, WHICH, &[("UNKNOWN", "set")]);
    assert_eq!(sources, "which=a\n");
    assert_eq!(bundle, sources);
}

// perf/startup only: the build answers `${commands[tool]:A}` as `${${:-/path}:A}`,
// and zsh 5.9 leaves its token for `-` in an unquoted `:A` or `:P` of a nested
// `${:-word}` (`zsh -fc 'print -r -- ${(V)${${:-/tmp/a-b}:A}}'`).
#[test]
fn a_command_path_with_a_dash_resolves_to_the_path_zsh_gives() {
    let part = "path=($HOME/my-tools $path)\ntool_real=${commands[tool]:A}\ntool_home=${commands[tool]:A:h}\n";
    let root = fixture(part);
    fs::create_dir_all(root.path().join("my-tools")).unwrap();
    executable(&root.path().join("my-tools/tool"), "#!/bin/sh\n");
    assert!(build(root.path()).success());
    let report = r#"[[ -x $tool_real ]] && print runs || print "does not run"; print -r -- ${(V)tool_home:t}"#;
    let bundle = shell(root.path(), true, report, &[]).stdout;
    let sources = shell(root.path(), false, report, &[]).stdout;
    assert_eq!(sources, "runs\nmy-tools\n");
    assert_eq!(bundle, sources);
}

// main has this one too: `$(command -v name)` and `$(emulate)` are replaced by
// their text also where they stand inside `${...}`, which then names a parameter.
#[test]
fn a_command_substitution_inside_an_expansion_keeps_its_value() {
    let part = "probe_dir=${$(command -v probe):h:t}\nmode=${$(emulate):u}\n";
    let (bundle, sources) = both(part, r#"print -r -- "$probe_dir $mode""#, &[]);
    assert_eq!(sources, "bin ZSH\n");
    assert_eq!(bundle, sources);
}

// main has this one too: outside a function `local name` is `typeset name`,
// which prints a set name and leaves it as it is.
#[test]
fn local_outside_a_function_leaves_a_set_name_its_value() {
    let part = "kept=value\nlocal kept\n\
                if [[ -n $kept ]]; then\n  dir=$HOME/a\nelse\n  dir=$HOME/b\nfi\n";
    let (bundle, sources) = both(part, WHICH, &[]);
    assert_eq!(sources, "kept=value\nwhich=a\n");
    assert_eq!(bundle, sources);
}

// main has this one too: a name made local on one path only is the caller's on the other.
#[test]
fn a_name_made_local_on_one_path_is_the_callers_on_the_other() {
    let part = "dir=$HOME/b\nchoose() {\n  if [[ -n $UNKNOWN ]]; then local dir; fi\n  dir=$HOME/a\n}\nchoose\n";
    let (bundle, sources) = both(part, WHICH, &[]);
    assert_eq!(sources, "which=a\n");
    assert_eq!(bundle, sources);
}

// main has these too: `,`, `^^` and `?:` bind looser than or as loose as `||`
// and `&&`, and the build splits the expression at `||` and `&&` first
// (src/compile/truth.rs, arithmetic_truth).
#[test]
fn an_arithmetic_test_is_decided_as_zsh_reads_its_operators() {
    let part = "(( $+commands[probe] || 1, 0 )) && comma=ran\n\
                (( $+commands[probe] || 0 ^^ 1 )) && xor=ran\n\
                n=5\n(( n ? 0 : 0 || $+commands[probe] )) && ternary=ran\n\
                (( $+commands[absent] && 1, 1 )) && last=ran\n";
    let report = r#"print -r -- "comma=$comma xor=$xor ternary=$ternary last=$last""#;
    let (bundle, sources) = both(part, report, &[]);
    assert_eq!(sources, "comma= xor= ternary= last=ran\n");
    assert_eq!(bundle, sources);
}

// main has these too. dff27da counts `~name` and `=name` in the words of a
// command; zsh also expands them in the value of an assignment and of a
// declaration, and an arithmetic error or an assignment to a read-only name
// ends the file the same way.
#[test]
fn an_assignment_zsh_refuses_may_end_its_file_there() {
    for refused in [
        "tools=~no-such-user-or-directory/bin",
        "export EDITOR==no-such-command",
        "PATH=$PATH:~no-such-user-or-directory/bin",
        "zero=0\n: $(( 1 / zero ))",
        "readonly fixed=1\nfixed=2",
    ] {
        let part = format!("{refused}\ndir=$HOME/a\n");
        let (bundle, sources) = both(&part, WHICH, &[]);
        assert_eq!(sources, "which=b\n", "{refused}");
        assert_eq!(bundle, sources, "{refused}");
    }
}

// perf/startup only: main keeps both statements. With `ksh_arrays` on,
// `$+commands[probe]` is `$+commands` then `[probe]`, which arithmetic refuses.
#[test]
fn a_command_test_under_ksh_arrays_is_left_to_zsh() {
    let part = "setopt ksh_arrays\n(( $+commands[probe] )) && math=yes || math=no\n\
                has_cmd probe && helper=yes || helper=no\nunsetopt ksh_arrays\n";
    let (bundle, sources) = both(part, r#"print -r -- "$math $helper""#, &[]);
    assert_eq!(bundle, sources);
}

// main has this one too: an `else` arm that opens with an anonymous function on
// the line of `else` is dropped with the arm the build decided does not run.
#[test]
fn an_else_arm_that_opens_with_an_anonymous_function_still_runs() {
    let part = "if has_cmd absent; then seen+=then; else () { seen+=anon }; seen+=after; fi\n";
    let (bundle, sources) = both(part, r#"print -r -- "seen=$seen""#, &[]);
    assert_eq!(sources, "seen=anonafter\n");
    assert_eq!(bundle, sources);
}

// main has this one too: zsh reads an open `(` in a pattern on to the end of
// the file and refuses the word, which ends that file. Compiled into the
// bundle the word runs on into the bundle's own text and ends the bundle.
#[test]
fn a_pattern_left_open_at_the_end_of_a_file_ends_only_that_file() {
    let part = "print $HOME/nonexistent/*(\nunreached=1\n";
    let root = fixture(part);
    assert!(build(root.path()).success());
    let report = r#"print -r -- "which=$which""#;
    let bundle = shell(root.path(), true, report, &[]).stdout;
    let sources = shell(root.path(), false, report, &[]).stdout;
    assert_eq!(sources, "which=b\n");
    assert_eq!(bundle, sources);
}

// main has this one too: a pattern that ends in `/` names each directory with
// the slash, and the build's expansion of it drops the slash.
#[test]
fn a_glob_that_ends_in_a_slash_keeps_the_slash() {
    let part = "for plugin in $HOME/plugins/*/(N); do\n  source ${plugin}init.zsh\ndone\n";
    let root = fixture(part);
    fs::create_dir_all(root.path().join("plugins/one")).unwrap();
    fs::write(root.path().join("plugins/one/init.zsh"), "dir=$HOME/a\n").unwrap();
    assert!(build(root.path()).success());
    let bundle = shell(root.path(), true, WHICH, &[]).stdout;
    let sources = shell(root.path(), false, WHICH, &[]).stdout;
    assert_eq!(sources, "which=a\n");
    assert_eq!(bundle, sources);
}
