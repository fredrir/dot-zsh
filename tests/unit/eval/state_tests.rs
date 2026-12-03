use std::collections::BTreeMap;
use std::rc::Rc;

use super::*;

fn state() -> State {
    State::new(
        BTreeMap::from([
            (
                "HOMEBREW_PREFIX".to_string(),
                Some("/opt/homebrew".to_string()),
            ),
            ("ABSENT".to_string(), None),
        ]),
        "macie".into(),
        vec![PathBuf::from("/usr/bin")],
    )
}

#[test]
fn unassigned_names_follow_their_origin() {
    let state = state();
    assert_eq!(
        state.var("HOMEBREW_PREFIX"),
        Var::Scalar("/opt/homebrew".into())
    );
    assert_eq!(state.var("ABSENT"), Var::Unset);
    assert_eq!(state.var("plugins"), Var::Unset);
    assert_eq!(state.var("fpath"), Var::Unknown);
    assert_eq!(state.var("VSCODE_INJECTION"), Var::Unknown);
    assert_eq!(state.var("HOST"), Var::Scalar("macie".into()));
}

#[test]
fn parameters_the_shell_sets_itself_are_not_unset() {
    let state = state();
    for name in ["_", "match", "prompt", "histchars"] {
        assert_eq!(state.var(name), Var::Unknown, "{name}");
    }
    assert_eq!(state.var("IFS"), Var::Scalar(" \t\n\0".into()));
}

#[test]
fn path_and_its_array_stay_tied() {
    let mut state = state();
    state.prepend_path(&[PathBuf::from("/opt/bin"), PathBuf::from("/usr/bin")]);
    assert_eq!(
        state.var("path"),
        Var::Array(vec!["/opt/bin".into(), "/usr/bin".into()])
    );
    state.set("PATH", Var::Scalar("/x:/y".into()));
    assert_eq!(
        state.var("path"),
        Var::Array(vec!["/x".into(), "/y".into()])
    );
}

#[test]
fn branches_keep_only_shared_facts() {
    let mut left = state();
    let mut right = state();
    left.set("A", Var::Scalar("1".into()));
    right.set("A", Var::Scalar("1".into()));
    left.set("B", Var::Scalar("1".into()));
    right.prepend_path(&[PathBuf::from("/opt/bin")]);
    left.merge(&right);
    assert_eq!(left.var("A"), Var::Scalar("1".into()));
    assert_eq!(left.var("B"), Var::Unknown);
    assert_eq!(left.var("path"), Var::Unknown);
}

#[test]
fn locals_are_restored_when_the_frame_ends() {
    let mut state = state();
    state.set("x", Var::Scalar("outer".into()));
    state.push_frame();
    state.declare_local("x");
    state.set("x", Var::Scalar("inner".into()));
    state.set("y", Var::Scalar("global".into()));
    state.pop_frame();
    assert_eq!(state.var("x"), Var::Scalar("outer".into()));
    assert_eq!(state.var("y"), Var::Scalar("global".into()));
}

#[test]
fn all_export_exports_what_is_assigned_while_it_is_on() {
    let mut state = state();
    state.options.switch("all_export", true);
    state.set("x", Var::Scalar("1".into()));
    state.options.switch("allexport", false);
    state.set("y", Var::Scalar("1".into()));
    assert!(state.exported().any(|name| name == "x"));
    assert!(!state.exported().any(|name| name == "y"));
    assert!(state.exports_known());
    state.options.forget("allexport");
    state.set("z", Var::Scalar("1".into()));
    assert!(!state.exports_known());
}

#[test]
fn attributes_shape_what_later_assignments_store() {
    let mut state = state();
    state.set("list", Var::Array(vec!["a".into(), "a".into(), "b".into()]));
    state.mark("list", Attribute::Unique);
    assert_eq!(state.var("list"), Var::Array(vec!["a".into(), "b".into()]));
    state.set("PATH", Var::Scalar("/a:/b:/a".into()));
    state.mark("PATH", Attribute::Unique);
    assert_eq!(state.var("PATH"), Var::Scalar("/a:/b".into()));
    state.set("n", Var::Scalar("1+1".into()));
    state.mark("n", Attribute::Transformed);
    assert_eq!(state.var("n"), Var::Unknown);
    state.set("kept", Var::Scalar("1".into()));
    state.mark("kept", Attribute::Readonly);
    assert_eq!(state.var("kept"), Var::Scalar("1".into()));
    state.set("kept", Var::Scalar("2".into()));
    assert_eq!(state.var("kept"), Var::Unknown);
}

#[test]
fn a_tied_parameter_set_leaves_its_partner_unknown() {
    let mut state = state();
    state.set("fpath", Var::Array(vec!["/a".into()]));
    state.set("FPATH", Var::Scalar("/b".into()));
    assert_eq!(state.var("fpath"), Var::Unknown);
}

#[test]
fn after_code_the_build_cannot_read_no_parameter_is_known() {
    let mut state = state();
    state.forget_vars();
    for name in ["HOST", "HOMEBREW_PREFIX", "plugins", "path"] {
        assert_eq!(state.var(name), Var::Unknown, "{name}");
    }
    assert!(!state.exports_known());
    state.forget_functions();
    assert!(state.opaque("anything", false));
    assert!(!state.opaque("anything", true));
}

#[test]
fn a_function_defined_otherwise_on_two_paths_has_an_unknown_body() {
    let function = |fingerprint| Function {
        file: PathBuf::new(),
        fingerprint,
        body: Rc::default(),
    };
    let mut left = state();
    let mut right = state();
    left.define_function("f", function(1));
    right.define_function("f", function(2));
    left.define_function("g", function(3));
    left.merge(&right);
    assert!(left.opaque("f", true));
    assert!(!left.opaque("g", true));
    assert!(!left.functions.contains_key("g"));
}

#[test]
fn positional_parameters_and_zero_follow_the_frame() {
    let mut state = state();
    assert_eq!(state.var("1"), Var::Unknown);
    state.set_zero(Some("/x.zsh".into()));
    state.push_frame();
    state.set_positional(Some(vec!["a".into()]));
    state.set_zero(Some("f".into()));
    assert_eq!(state.var("1"), Var::Scalar("a".into()));
    assert_eq!(state.var("2"), Var::Unset);
    assert_eq!(state.var("0"), Var::Scalar("f".into()));
    state.pop_frame();
    assert_eq!(state.var("0"), Var::Scalar("/x.zsh".into()));
}
