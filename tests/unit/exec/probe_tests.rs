use std::ffi::OsString;

use super::*;

const ALIASES: &str = "alias ll='ls -l'\nalias e='print -r -- E '";

const SAME: [&str; 5] = [ALIASES, "ll /tmp", "ls -l /tmp", ALIASES, "\\ll /tmp"];

fn check(parts: [&str; 5]) -> Check {
    let zsh = crate::verify::shell_path(&crate::build::Environment::capture()).unwrap();
    let env = Vars::from([(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))]);
    Check::new(&zsh, &env, parts)
}

fn alone(check: &Check) -> Option<String> {
    cache::run(&check.argv(), &check.zsh, &check.env, TIMEOUT)
        .unwrap()
        .ok()
}

fn mixed() -> Vec<Check> {
    vec![
        check(SAME),
        check([ALIASES, "ll /tmp", "ls /tmp", ALIASES, "\\ll /tmp"]),
        check([ALIASES, "if ll; then", "if ls -l; then", "", "x"]),
        check(["alias ll='ls", "ll", "ls", "", "x"]),
        check([ALIASES, "e ll \\\n", "print -r -- E ls -l \\\n", "", "x"]),
        check([ALIASES, "x", "x", ALIASES, "ll /tmp"]),
        check(["setopt ksh_arrays no_aliases", "ll", "ll", "", "x"]),
        check(SAME),
    ]
}

#[test]
fn checks_asked_together_are_answered_as_each_is_alone() {
    let checks = mixed();
    let each: Vec<Option<String>> = checks.iter().map(alone).collect();
    let same: Vec<bool> = each
        .iter()
        .map(|printed| printed.as_deref() == Some("same\n"))
        .collect();
    assert_eq!(
        same,
        [true, false, false, false, true, false, false, true],
        "{each:?}"
    );
    assert_eq!(asked_together(&checks), each);
    assert_eq!(same_expansions(&checks), each);
    let many: Vec<Check> = (0..9).flat_map(|_| mixed()).collect();
    let each: Vec<Option<String>> = (0..9).flat_map(|_| each.clone()).collect();
    assert_eq!(same_expansions(&many), each);
    assert_eq!(same_expansions(&[]), Vec::<Option<String>>::new());
}

#[test]
fn a_check_that_ends_its_shell_early_answers_for_itself_alone() {
    let early = check([ALIASES, "}; exit 0; {", "x", "", "x"]);
    assert_eq!(alone(&early).as_deref(), Some(""));
    let checks = [check(SAME), early, check(SAME)];
    let printed = asked_together(&checks);
    assert_eq!(printed[1].as_deref(), Some(""));
    assert!(!same(""));
    assert_eq!(printed[0].as_deref(), Some("same\n"));
    assert_eq!(printed[2].as_deref(), Some("same\n"));
}

#[test]
fn a_zsh_whose_output_is_not_one_answer_for_each_check_answers_none() {
    let framed = "}; print -rn -- $'same\\n\\0mark 0\\0'; exit 0; {";
    let checks = [check(SAME), check([ALIASES, framed, "x", "", "x"])];
    assert_eq!(asked_together(&checks), [None, None]);
    assert_eq!(asked_together(&checks[..1])[0].as_deref(), Some("same\n"));

    let whole = |output: &str| answers(output, "mark", 2);
    assert_eq!(
        whole("same\n\0mark 0\0\0mark 1\0"),
        Some(vec![Some("same\n".to_string()), None])
    );
    assert_eq!(whole("same\n\0mark 0\0"), None);
    assert_eq!(whole("same\n\0mark 0\0\0mark 1\0x"), None);
    assert_eq!(whole("same\n\0other 0\0\0mark 1\0"), None);
    assert_eq!(whole("same\n\0mark 0\0\0mark \0"), None);
    assert_eq!(whole("a\0b\0mark 0\0\0mark 0\0"), None);
}

#[test]
fn a_zsh_is_given_no_more_than_a_command_line_holds() {
    let long = "x".repeat(TOGETHER / 3);
    let checks = [
        check(SAME),
        check(SAME),
        check(["", &long, "", "", ""]),
        check(["", &long, "", "", ""]),
        check(["", &long, "", "", ""]),
        check(SAME),
    ];
    assert_eq!(batches(&checks, 9), [0..4, 4..6]);
    assert_eq!(batches(&checks, 3), [0..3, 3..6]);
    assert_eq!(batches(&checks[..2], 1), [0..1, 1..2]);
    let mut other = check(SAME);
    other.env.insert("LANG".into(), "C".into());
    assert_eq!(
        batches(&[check(SAME), other, check(SAME)], 9),
        [0..1, 1..2, 2..3]
    );
}
