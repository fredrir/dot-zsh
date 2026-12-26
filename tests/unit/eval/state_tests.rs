use std::collections::BTreeMap;
use std::rc::Rc;

use super::*;
use crate::eval::options::{Held, TableRead};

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
    assert_eq!(state.var("path"), Var::Unknown);
    assert_eq!(state.var("PATH"), Var::Unknown);
    state.set("PATH", Var::Scalar("/x:/y".into()));
    assert_eq!(
        state.var("path"),
        Var::Array(vec!["/x".into(), "/y".into()])
    );
    state.prepend_path(&[PathBuf::from("/opt/bin"), PathBuf::from("/y")]);
    assert_eq!(state.var("PATH"), Var::Scalar("/opt/bin:/y:/x".into()));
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
        under: Under::Own,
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

// `merge` name by name, with no map shared: what both states hold alike
// stays, and what one of them holds otherwise or not at all is not known
fn merged_one_by_one(mine: &State, other: &State) -> State {
    let mut state = mine.clone();
    if state.forgotten != other.forgotten {
        state.forget_vars();
    }
    for (frame, theirs) in state.frames.iter_mut().zip(&other.frames) {
        if frame.positional != theirs.positional {
            frame.positional = None;
        }
        let locals = frame.locals.keys().chain(theirs.locals.keys());
        for name in locals.cloned().collect::<BTreeSet<String>>() {
            let (one, two) = (frame.locals.get(&name), theirs.locals.get(&name));
            if one != two || theirs.partly.contains(&name) {
                frame.partly.insert(name.clone());
            }
            if let (None, Some(saved)) = (one, two) {
                frame.locals.insert(name, saved.clone());
            }
        }
    }
    if state.zero != other.zero {
        state.zero = None;
    }
    let names: BTreeSet<String> = state
        .vars
        .keys()
        .chain(other.vars.keys())
        .cloned()
        .collect();
    for name in names {
        let (mine, theirs) = (state.var(&name), other.var(&name));
        if mine == theirs && mine != Var::Unknown {
            continue;
        }
        let roots = |state: &State| match state.var(&name) {
            Var::Unknown => state.root_causes(&name),
            _ => BTreeSet::new(),
        };
        let mut joined = roots(&state);
        joined.extend(roots(other));
        if joined != BTreeSet::from([name.clone()]) {
            state.causes.insert(name.clone(), joined);
        }
        state.vars.insert(name, Var::Unknown);
    }
    if state.path != other.path {
        state.path = match (&state.path, &other.path) {
            (Some(mine), Some(theirs)) => mine.join(theirs),
            _ => None,
        };
    }
    for name in mine.exported.iter().chain(other.exported.iter()) {
        let one_path = mine.exported.contains(name) != other.exported.contains(name);
        if one_path || other.perhaps_exported.contains(name) {
            state.perhaps_exported.insert(name.clone());
        }
        state.exported.names.insert(name.clone());
    }
    state.exported.any |= other.exported.any;
    for name in mine.attributes.keys().chain(other.attributes.keys()) {
        if mine.attributes.get(name) != other.attributes.get(name) {
            state
                .attributes
                .insert(name.clone(), Attribute::Transformed);
        }
    }
    for name in HOOK_ARRAYS {
        let either = mine.members(name).zip(other.members(name));
        state.members.remove(*name);
        if let (Some((mut held, theirs)), Some(Var::Unknown)) = (either, state.vars.get(*name)) {
            held.extend(theirs);
            state.members.insert((*name).to_string(), held);
        }
    }
    state.options.merge(&other.options);
    join_functions(&mut state, mine, other);
    state.opaque.any |= other.opaque.any;
    state.aliases.retain(|name| other.aliases.contains(name));
    state.alias_table.merge(&other.alias_table);
    state.omz_alias_styles |= other.omz_alias_styles;
    state
        .styles
        .names
        .extend(other.styles.names.iter().cloned());
    state.styles.any |= other.styles.any;
    state
        .shapes
        .retain(|name, shape| other.shape(name) == Some(shape.as_str()));
    state
        .snapshots
        .retain(|name, snapshot| other.snapshots.get(name) == Some(snapshot));
    state
}

fn join_functions(state: &mut State, mine: &State, other: &State) {
    let named = |state: &State| -> Vec<String> {
        let read = state.functions.keys().cloned();
        let rest = state.opaque.names.iter().chain(state.perhaps.keys());
        read.chain(rest.cloned()).collect()
    };
    // the bodies the name may have, whether one is unread, whether it may be no function
    let cases = |state: &State, name: &String| -> (Vec<Function>, bool, bool) {
        if let Some(function) = state.functions.get(name) {
            return (vec![function.clone()], false, false);
        }
        if state.opaque.names.contains(name) {
            return (Vec::new(), true, false);
        }
        match state.perhaps.get(name) {
            Some(perhaps) => (perhaps.bodies.clone(), perhaps.unread, perhaps.absent),
            None => (Vec::new(), false, true),
        }
    };
    for name in named(mine).into_iter().chain(named(other)) {
        let (mut bodies, unread, absent) = cases(mine, &name);
        let (theirs, their_unread, their_absent) = cases(other, &name);
        bodies.extend(theirs);
        bodies.sort_by(|a, b| (a.fingerprint, &a.file).cmp(&(b.fingerprint, &b.file)));
        bodies.dedup();
        let unread = unread || their_unread || bodies.len() > 4;
        let absent = absent || their_absent;
        if unread {
            bodies.clear();
        }
        state.functions.remove(&name);
        state.opaque.names.remove(&name);
        state.perhaps.remove(&name);
        match (bodies.as_slice(), unread, absent) {
            ([body], false, false) => {
                state.functions.insert(name, body.clone());
            }
            ([], false, true) => {}
            (_, true, false) => {
                state.opaque.names.insert(name);
            }
            _ => {
                let perhaps = Perhaps {
                    bodies,
                    unread,
                    absent,
                };
                state.perhaps.insert(name, perhaps);
            }
        }
    }
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % sides
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.roll(from.len())]
    }
}

const NAMES: &[&str] = &[
    "A",
    "B",
    "C",
    "x",
    "y",
    "PATH",
    "path",
    "FPATH",
    "fpath",
    "1",
    "HOMEBREW_PREFIX",
    "argv",
    "chpwd_functions",
];

fn value(dice: &mut Dice) -> Var {
    match dice.roll(5) {
        0 => Var::Unknown,
        1 => Var::Unset,
        2 => Var::Array(vec!["/a".into(), "/b".into(), "/a".into()]),
        _ => Var::Scalar(dice.pick(&["1", "2", "/a:/b:/a"]).into()),
    }
}

fn change(state: &mut State, dice: &mut Dice) {
    let name = dice.pick(NAMES);
    let attribute = [
        Attribute::Unique,
        Attribute::Transformed,
        Attribute::Readonly,
    ];
    match dice.roll(28) {
        0..=5 => state.set(name, value(dice)),
        6 => state.forget(name),
        7 => state.mark(name, attribute[dice.roll(3)]),
        8 => state.export(name, dice.roll(2) == 0),
        9 => state.set_shape(name, dice.pick(&["/\u{1}", "x\u{1}"]).into()),
        10 => state.set_causes(name, &[dice.pick(NAMES).to_string()]),
        11 => state.set_snapshot(
            name,
            Snapshot {
                held: Held::OptionNames(TableRead::OnNames),
                options: Options::default(),
                aliases: Some(dice.roll(2) == 0),
            },
        ),
        12 => state.define_function(
            dice.pick(&["f", "g", "h"]),
            Function {
                file: PathBuf::from(dice.pick(&["/one", "/two"])),
                fingerprint: dice.roll(2) as u64,
                body: Rc::default(),
                under: Under::Own,
            },
        ),
        13 => state.define_opaque(dice.pick(&["f", "g", "h"])),
        14 => state.remove_function(dice.pick(&["f", "g", "h"])),
        15 => state.prepend_path(&[PathBuf::from(dice.pick(&["/opt/bin", "/usr/bin"]))]),
        16 => {
            state.push_frame();
            state.declare_local(name);
            state.set_positional(Some(vec![dice.pick(&["a", "b"]).into()]));
            state.set(name, value(dice));
            if dice.roll(2) == 0 {
                state.pop_frame();
            }
        }
        17 => state.define_style((dice.roll(3) > 0).then(|| dice.pick(&["one", "two"]))),
        18 => {
            let alias = dice.pick(&["ll", "la", "gs"]);
            match dice.roll(3) {
                0 => state.aliases.remove(alias),
                _ => state.aliases.insert(alias.to_string()),
            };
        }
        19 => state
            .options
            .switch(dice.pick(&["extendedglob", "allexport"]), dice.roll(2) == 0),
        20 => state.unset_matching(|candidate| candidate == name),
        21 => {
            state.set_zero(Some(dice.pick(&["/x.zsh", "f"]).into()));
        }
        22 if dice.roll(6) == 0 => state.forget_vars(),
        23 if dice.roll(6) == 0 => state.forget_functions(),
        24 => state.declare_local(name),
        25 => {
            let held = state.members("chpwd_functions");
            state.forget("chpwd_functions");
            if let Some(mut held) = held {
                held.insert(dice.pick(&["one", "two", "three"]).into());
                state.hold("chpwd_functions", held);
            }
        }
        26 => state.pop_frame(),
        _ => state.omz_alias_styles |= dice.roll(8) == 0,
    }
}

#[test]
fn merging_leaves_what_merging_name_by_name_left() {
    for seed in 0..3000 {
        let mut dice = Dice(seed);
        let mut base = state();
        for _ in 0..dice.roll(12) {
            change(&mut base, &mut dice);
        }
        let (mut left, mut right) = (base.clone(), base.clone());
        for _ in 0..dice.roll(6) {
            change(&mut left, &mut dice);
        }
        for _ in 0..dice.roll(6) {
            change(&mut right, &mut dice);
        }
        let expected = merged_one_by_one(&left, &right);
        let mut merged = left.clone();
        merged.merge(&right);
        assert_eq!(merged, expected, "seed {seed}");
        let mut again = merged.clone();
        again.merge(&merged);
        assert_eq!(again, merged_one_by_one(&merged, &merged), "seed {seed}");
        assert_eq!(again, merged, "seed {seed}");
        if left.frames.len() == right.frames.len() {
            let mut other_way = right.clone();
            other_way.merge(&left);
            assert_eq!(known(&other_way), known(&merged), "seed {seed}");
        }
    }
}

// what a state says of functions, locals and exports, whichever side it was merged from
fn known(state: &State) -> impl PartialEq + std::fmt::Debug {
    let functions: Vec<&String> = state.functions.keys().collect();
    let partly: Vec<&BTreeSet<String>> = state.frames.iter().map(|frame| &frame.partly).collect();
    (
        functions,
        state.opaque.clone(),
        state.perhaps.clone(),
        state.exported.clone(),
        state.perhaps_exported.clone(),
        state.attributes.clone(),
        partly,
    )
}

#[test]
fn a_clone_shares_what_neither_state_has_written_since() {
    let mut first = state();
    first.set("A", Var::Scalar("1".into()));
    first.define_opaque("f");
    first.set("gone", Var::Unknown);
    first.set_shape("gone", "/\u{1}".into());
    let mut second = first.clone();
    assert!(second.vars.same(&first.vars) && second.functions.same(&first.functions));

    second.set("A", Var::Scalar("1".into()));
    second.export("B", false);
    second.remove_function("g");
    second.merge(&first);
    assert!(second.vars.same(&first.vars) && second.shapes.same(&first.shapes));
    assert!(second.exported.names.same(&first.exported.names));
    assert!(second.opaque.names.same(&first.opaque.names));

    second.set("A", Var::Scalar("2".into()));
    assert!(!second.vars.same(&first.vars) && second.shapes.same(&first.shapes));
    assert_eq!(first.var("A"), Var::Scalar("1".into()));
    second.merge(&first);
    assert_eq!(second.var("A"), Var::Unknown);
    assert_eq!(first.var("A"), Var::Scalar("1".into()));
}

#[test]
fn a_name_local_on_one_path_only_is_unknown_once_the_frame_ends() {
    let mut declared = state();
    declared.set("x", Var::Scalar("outer".into()));
    declared.push_frame();
    let mut assigned = declared.clone();
    assigned.set("x", Var::Scalar("changed".into()));
    declared.declare_local("x");
    declared.set("x", Var::Scalar("5".into()));
    declared.merge(&assigned);
    declared.pop_frame();
    assert_eq!(declared.var("x"), Var::Unknown);
}

fn defined(file: &str) -> Function {
    Function {
        file: PathBuf::from(file),
        fingerprint: 1,
        body: Rc::default(),
        under: Under::Own,
    }
}

#[test]
fn a_function_one_path_defines_or_removes_may_be_one_where_the_paths_join() {
    let mut base = state();
    base.define_function("kept", defined("/one"));
    base.define_function("removed", defined("/one"));
    base.define_opaque("loaded");
    let mut one = base.clone();
    one.define_function("added", defined("/one"));
    one.define_opaque("autoloaded");
    one.remove_function("removed");
    one.remove_function("loaded");
    one.define_function("kept", defined("/two"));

    for (mut joined, other) in [(one.clone(), base.clone()), (base.clone(), one.clone())] {
        joined.merge(&other);
        for name in ["added", "autoloaded", "removed", "loaded"] {
            assert!(!joined.functions.contains_key(name), "{name}");
            assert!(
                joined.opaque(name, false) && !joined.opaque(name, true),
                "{name}"
            );
        }
        assert!(joined.opaque("kept", true) && !joined.functions.contains_key("kept"));
        assert!(!joined.opaque("never", false) && !joined.any_function());

        joined.define_function("added", defined("/one"));
        joined.remove_function("removed");
        joined.define_opaque("loaded");
        assert!(joined.functions.contains_key("added") && !joined.opaque("added", false));
        assert!(!joined.opaque("removed", false));
        assert!(joined.opaque("loaded", true));
    }
}

#[test]
fn a_hook_array_the_paths_do_not_agree_on_holds_the_words_of_every_value() {
    let array = |words: &[&str]| Var::Array(words.iter().map(|word| (*word).to_string()).collect());
    let words = |words: &[&str]| -> BTreeSet<String> {
        words.iter().map(|word| (*word).to_string()).collect()
    };
    let base = state();
    assert_eq!(base.members("chpwd_functions"), Some(BTreeSet::new()));
    let mut one = base.clone();
    one.set("chpwd_functions", array(&["first", "second"]));
    let mut two = base.clone();
    two.set("chpwd_functions", array(&["second", "third"]));

    let mut joined = one.clone();
    joined.merge(&base);
    assert_eq!(joined.var("chpwd_functions"), Var::Unknown);
    assert_eq!(
        joined.members("chpwd_functions"),
        Some(words(&["first", "second"]))
    );
    joined.merge(&two);
    let all = words(&["first", "second", "third"]);
    assert_eq!(joined.members("chpwd_functions"), Some(all.clone()));
    let mut same = joined.clone();
    same.merge(&one);
    assert_eq!(same, joined);

    let mut local = joined.clone();
    local.push_frame();
    local.declare_local("chpwd_functions");
    local.set("chpwd_functions", array(&["inner"]));
    assert_eq!(local.members("chpwd_functions"), Some(words(&["inner"])));
    local.pop_frame();
    assert_eq!(local.members("chpwd_functions"), None);

    let mut lost = joined.clone();
    lost.forget("chpwd_functions");
    assert_eq!(lost.members("chpwd_functions"), None);
    lost.merge(&joined);
    assert_eq!(lost.members("chpwd_functions"), None);
    lost.hold("chpwd_functions", all.clone());
    assert_eq!(lost.members("chpwd_functions"), Some(all));
    lost.forget_vars();
    assert_eq!(lost.members("chpwd_functions"), None);

    let mut other = base.clone();
    other.set("precmd_functions", Var::Unknown);
    other.hold("precmd_functions", words(&["never"]));
    assert_eq!(other.members("precmd_functions"), None);
}

#[test]
fn a_function_the_paths_do_not_agree_on_keeps_every_body_the_build_read() {
    let mut base = state();
    base.define_function("kept", defined("/one"));
    base.define_function("removed", defined("/one"));
    let mut one = base.clone();
    one.define_function("added", defined("/one"));
    one.define_function("kept", defined("/two"));
    one.define_opaque("autoloaded");
    one.remove_function("removed");

    for (mut joined, other) in [(one.clone(), base.clone()), (base.clone(), one.clone())] {
        joined.merge(&other);
        for name in ["added", "removed"] {
            let perhaps = joined.perhaps(name).unwrap();
            assert_eq!(perhaps.bodies, [defined("/one")], "{name}");
            assert!(perhaps.absent && !perhaps.unread, "{name}");
        }
        let kept = joined.perhaps("kept").unwrap();
        assert_eq!(kept.bodies, [defined("/one"), defined("/two")]);
        assert!(!kept.absent && !kept.unread);
        assert!(joined.perhaps("autoloaded").is_none() && joined.opaque("autoloaded", false));
        assert!(joined.perhaps("never").is_none() && !joined.opaque("never", false));

        let mut again = joined.clone();
        again.merge(&one);
        assert_eq!(again, joined);
        let mut third = joined.clone();
        third.define_function("kept", defined("/three"));
        third.remove_function("added");
        third.merge(&joined);
        assert_eq!(third.perhaps("kept").unwrap().bodies.len(), 3);
        assert_eq!(third.perhaps("added"), joined.perhaps("added"));
        third.define_opaque("kept");
        third.merge(&joined);
        assert!(third.perhaps("kept").is_none() && third.opaque("kept", true));
    }
}

#[test]
fn more_bodies_than_the_build_follows_make_a_function_it_has_not_read() {
    let body = |file: &str| defined(file);
    let mut joined = state();
    joined.define_function("f", body("/0"));
    for file in ["/1", "/2", "/3"] {
        let mut other = state();
        other.define_function("f", body(file));
        joined.merge(&other);
    }
    assert_eq!(joined.perhaps("f").unwrap().bodies.len(), 4);
    let mut other = state();
    other.define_function("f", body("/4"));
    joined.merge(&other);
    assert!(joined.perhaps("f").is_none() && joined.opaque("f", true));
}

#[test]
fn a_name_one_path_exports_leaves_commands_unknown_once_it_has_a_value() {
    let mut one = state();
    one.export("ONLY", true);
    let mut joined = state();
    joined.merge(&one);
    assert!(joined.exports_known());
    assert_eq!(
        joined.exported().collect::<Vec<_>>(),
        ["HOMEBREW_PREFIX", "ONLY"]
    );
    joined.set("ONLY", Var::Scalar("value".into()));
    assert!(!joined.exports_known());
    joined.set("ONLY", Var::Unknown);
    assert!(joined.exports_known());
    joined.set("ONLY", Var::Scalar("value".into()));
    joined.export("ONLY", true);
    assert!(joined.exports_known());

    let mut both = one.clone();
    both.set("ONLY", Var::Scalar("value".into()));
    both.merge(&one.clone());
    assert_eq!(both.var("ONLY"), Var::Unknown);
    both.set("ONLY", Var::Scalar("value".into()));
    assert!(both.exports_known());
}

#[test]
fn an_attribute_one_path_gives_a_name_leaves_its_later_values_unknown() {
    let mut one = state();
    one.set("list", Var::Array(vec!["a".into()]));
    let mut unique = one.clone();
    unique.mark("list", Attribute::Unique);
    for (mut joined, other) in [(one.clone(), unique.clone()), (unique, one)] {
        joined.merge(&other);
        assert_eq!(joined.var("list"), Var::Array(vec!["a".into()]));
        joined.set("list", Var::Array(vec!["a".into(), "a".into()]));
        assert_eq!(joined.var("list"), Var::Unknown);
    }
}

#[test]
fn a_name_both_paths_make_local_alike_is_the_callers_again_when_the_frame_ends() {
    let mut base = state();
    base.set("x", Var::Scalar("outer".into()));
    base.export("x", true);
    base.push_frame();
    base.declare_local("x");
    let mut one = base.clone();
    one.set("x", Var::Scalar("one".into()));
    let mut other = base.clone();
    other.set("x", Var::Scalar("other".into()));
    one.merge(&other);
    assert!(one.is_local("x"));
    assert_eq!(one.var("x"), Var::Unknown);
    one.pop_frame();
    assert_eq!(one.var("x"), Var::Scalar("outer".into()));
    assert!(one.exports_known());

    let mut late = state();
    late.set("x", Var::Scalar("outer".into()));
    late.export("x", true);
    late.push_frame();
    let plain = late.clone();
    late.declare_local("x");
    for (mut joined, other) in [(late.clone(), plain.clone()), (plain, late)] {
        joined.merge(&other);
        assert!(!joined.is_local("x"));
        joined.set("x", Var::Scalar("set".into()));
        joined.pop_frame();
        assert_eq!(joined.var("x"), Var::Unknown);
    }
}

fn under(emulation: &[&str]) -> State {
    let mut state = state();
    let words: Vec<Option<String>> = emulation
        .iter()
        .map(|word| Some((*word).to_string()))
        .collect();
    state
        .options
        .command(crate::syntax::known::Known::Emulate, &words);
    state
}

#[test]
fn under_another_emulation_an_assignment_leaves_the_name_unknown() {
    let mut state = under(&["sh"]);
    assert!(state.emulated());
    state.set("x", Var::Scalar("1".into()));
    assert_eq!(state.var("x"), Var::Unknown);
    state.set("x", Var::Unset);
    assert_eq!(state.var("x"), Var::Unset);
    state.set_word("x", "/etc/profile.d/a.sh".into());
    assert_eq!(state.var("x"), Var::Scalar("/etc/profile.d/a.sh".into()));
    assert_eq!(
        state.var("HOMEBREW_PREFIX"),
        Var::Scalar("/opt/homebrew".into())
    );

    let mut own = under(&["zsh"]);
    assert!(!own.emulated());
    own.set("x", Var::Scalar("1".into()));
    assert_eq!(own.var("x"), Var::Scalar("1".into()));
}

#[test]
fn a_function_is_followed_only_under_the_emulation_it_was_defined_under() {
    let there = |state: &State| match state.options.emulation() {
        Some(emulation) => Under::Other(emulation.clone()),
        None => Under::Own,
    };
    let function = |under| Function {
        under,
        ..defined("/one")
    };
    let (own, sh, ksh) = (state(), under(&["sh"]), under(&["ksh"]));
    let mut unnamed = sh.clone();
    unnamed.merge(&ksh);
    for (at, state) in [&own, &sh, &ksh, &unnamed].into_iter().enumerate() {
        for (from, other) in [&own, &sh, &ksh, &unnamed].into_iter().enumerate() {
            let follows = state.follows(&function(there(other)));
            assert_eq!(follows, at == from && at != 3, "{at} {from}");
        }
        assert!(!state.follows(&function(Under::Code)));
    }

    let mut state = sh.clone();
    state.define_function("f", function(there(&sh)));
    assert!(!state.opaque("f", true));
    state.options.command(
        crate::syntax::known::Known::Emulate,
        &[Some("zsh".to_string())],
    );
    assert!(state.opaque("f", true) && state.functions.contains_key("f"));
}

#[test]
fn a_function_code_elsewhere_may_have_set_is_one_the_build_has_not_read_or_none() {
    let mut state = state();
    state.define_function("f", defined("/one"));
    state.may_be_function("f");
    state.may_be_function("g");
    for name in ["f", "g"] {
        assert!(
            state.opaque(name, false) && !state.opaque(name, true),
            "{name}"
        );
        assert!(state.perhaps(name).is_none());
    }
}
