use std::ffi::OsStr;
use std::path::PathBuf;

use super::*;

fn vars(pairs: &[(&str, &str)]) -> Vars {
    pairs
        .iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect()
}

fn caller() -> Inherited {
    Inherited::new(&vars(&[
        ("HOME", "/home/u"),
        ("USER", "u"),
        ("LANG", "en_US.UTF-8"),
        ("LC_CTYPE", "UTF-8"),
        ("TERM", "xterm-256color"),
        ("TERMINFO", "/Applications/Term.app/terminfo"),
        ("TERM_PROGRAM", "WezTerm"),
        ("TERM_PROGRAM_VERSION", "20240203"),
        ("LC_TERMINAL", "iTerm2"),
        ("PATH", "/caller/bin"),
        ("ZDOTDIR", "/home/u/zdot"),
        ("XDG_CONFIG_HOME", "/home/u/.config"),
        ("XDG_RUNTIME_DIR", "/run/user/1"),
        ("SSH_AUTH_SOCK", "/tmp/agent"),
        ("SESSION_TOKEN", "secret"),
        ("TOOL_HOME", "/caller/tool"),
    ]))
}

fn state(ambient: &[(&str, Option<&str>)]) -> State {
    let ambient = ambient
        .iter()
        .map(|(name, value)| (name.to_string(), value.map(str::to_string)))
        .collect();
    State::new(ambient, "host".into(), vec![PathBuf::from("/state/bin")])
}

#[test]
fn a_command_sees_login_locale_terminal_type_and_base_directories_and_the_state_path() {
    assert_eq!(
        caller().command(&state(&[])),
        vars(&[
            ("HOME", "/home/u"),
            ("USER", "u"),
            ("LANG", "en_US.UTF-8"),
            ("LC_CTYPE", "UTF-8"),
            ("TERM", "xterm-256color"),
            ("TERMINFO", "/Applications/Term.app/terminfo"),
            ("XDG_CONFIG_HOME", "/home/u/.config"),
            ("PATH", "/state/bin"),
        ])
    );
}

#[test]
fn the_terminal_program_reaches_a_command_only_through_ambient() {
    let state = state(&[("TERM_PROGRAM", Some("vscode")), ("LC_TERMINAL", None)]);
    let env = caller().command(&state);
    assert_eq!(env.get(OsStr::new("TERM_PROGRAM")), Some(&"vscode".into()));
    for absent in ["TERM_PROGRAM_VERSION", "LC_TERMINAL"] {
        assert_eq!(env.get(OsStr::new(absent)), None, "{absent}");
    }
}

#[test]
fn ambient_and_exported_variables_known_to_the_build_are_passed() {
    let mut state = state(&[("TOOL_HOME", Some("/ambient/tool")), ("ABSENT", None)]);
    state.set("FOO", Var::Scalar("1".into()));
    state.export("FOO", true);
    state.set("PLAIN", Var::Scalar("not exported".into()));
    state.set("GUESS", Var::Unknown);
    state.export("GUESS", true);
    state.set("LANG", Var::Scalar("C".into()));
    state.set("USER", Var::Unset);
    let env = caller().command(&state);
    assert_eq!(
        env.get(OsStr::new("TOOL_HOME")),
        Some(&"/ambient/tool".into())
    );
    assert_eq!(env.get(OsStr::new("FOO")), Some(&"1".into()));
    assert_eq!(env.get(OsStr::new("LANG")), Some(&"C".into()));
    for absent in [
        "ABSENT",
        "PLAIN",
        "GUESS",
        "USER",
        "ZDOTDIR",
        "SESSION_TOKEN",
    ] {
        assert_eq!(env.get(OsStr::new(absent)), None, "{absent}");
    }

    state.set("FOO", Var::Unset);
    state.set("FOO", Var::Scalar("2".into()));
    assert_eq!(caller().command(&state).get(OsStr::new("FOO")), None);
}

#[test]
fn a_local_hides_an_exported_variable_until_its_function_returns() {
    let mut state = state(&[("TOOL_HOME", Some("/ambient/tool"))]);
    state.push_frame();
    state.declare_local("TOOL_HOME");
    state.set("TOOL_HOME", Var::Scalar("/local".into()));
    assert_eq!(caller().command(&state).get(OsStr::new("TOOL_HOME")), None);
    state.declare_local("BAR");
    state.set("BAR", Var::Scalar("1".into()));
    state.export("BAR", true);
    assert_eq!(
        caller().command(&state).get(OsStr::new("BAR")),
        Some(&"1".into())
    );
    state.pop_frame();
    let env = caller().command(&state);
    assert_eq!(
        env.get(OsStr::new("TOOL_HOME")),
        Some(&"/ambient/tool".into())
    );
    assert_eq!(env.get(OsStr::new("BAR")), None);
}

#[test]
fn an_unknown_path_is_the_callers_and_zsh_checks_get_no_path() {
    let mut state = state(&[]);
    state.forget("PATH");
    assert_eq!(
        caller().command(&state).get(OsStr::new("PATH")),
        Some(&"/caller/bin".into())
    );
    assert_eq!(caller().zsh().get(OsStr::new("PATH")), None);
    assert_eq!(
        caller().zsh().get(OsStr::new("HOME")),
        Some(&"/home/u".into())
    );
}
