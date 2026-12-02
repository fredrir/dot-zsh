#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::Bin;

#[test]
fn the_zsh_completions_are_printed() {
    let ran = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .args(["--completions", "zsh"])
        .run();
    assert!(ran.success(), "{}", ran.stderr);
    assert!(ran.stdout.contains("#compdef dot-zsh"), "{}", ran.stdout);
}

#[test]
fn a_missing_config_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    let ran = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--root")
        .arg(root.path())
        .run();
    assert!(!ran.success());
    assert!(
        ran.stderr.contains("config/zsh/build.toml"),
        "{}",
        ran.stderr
    );
}
