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
fn a_check_that_leaves_its_shell_early_is_the_only_one_left_unanswered() {
    let early = check([ALIASES, "}; exit 0; {", "x", "", "x"]);
    assert_eq!(alone(&early).as_deref(), Some(""));
    let printed = asked_together(&[check(SAME), early, check(SAME)]);
    assert_eq!(
        printed,
        [Some("same\n".to_string()), None, Some("same\n".to_string())]
    );

    let prints = check(["", "}; print other; {", "", "", "x"]);
    assert_eq!(alone(&prints).as_deref(), Some("other\nsame\n"));
    let printed = asked_together(&[check(SAME), prints, check(SAME)]);
    assert_eq!(printed[1].as_deref(), Some("other\nsame\n"));
    assert_eq!(printed[0], printed[2]);
    assert_eq!(printed[0].as_deref(), Some("same\n"));
}

#[test]
fn what_a_check_leaves_printing_behind_it_reaches_no_other_answer() {
    let behind = "}; { repeat 60 { print -rn -- behind; sleep 0.001 } } &; {";
    let checks = [check(["", behind, "", "", "x"]), check(SAME), check(SAME)];
    let printed = asked_together(&checks);
    assert_eq!(printed[0], None);
    assert_eq!(printed[1].as_deref(), Some("same\n"));
    assert_eq!(printed[2].as_deref(), Some("same\n"));
}

#[test]
fn a_zsh_whose_output_is_not_one_answer_for_each_check_answers_none() {
    let framed = "}; print -rn -- $'same\\nmark0\\0'; exit 0; {";
    let checks = [check(SAME), check([ALIASES, framed, "x", "", "x"])];
    assert_eq!(asked_together(&checks), [None, None]);
    assert_eq!(asked_together(&checks[..1])[0].as_deref(), Some("same\n"));

    let whole = |output: &str| answers(output, "mark", 2);
    assert_eq!(
        whole("same\nmark0\0mark1\0"),
        Some(vec![Some("same\n".to_string()), None])
    );
    assert_eq!(
        whole("a mark0 b\nmark0\0left early\0"),
        Some(vec![Some("a mark0 b\n".to_string()), None])
    );
    assert_eq!(whole("mark00\0mark\0"), Some(vec![None, None]));
    assert_eq!(whole("same\nmark0\0"), None);
    assert_eq!(whole("same\nmark0\0mark1\0x"), None);
    assert_eq!(whole("a\0b\0mark0\0"), None);
    assert_eq!(whole(""), None);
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

fn alike(emulation: &[&str], text: &str) -> bool {
    let zsh = crate::verify::shell_path(&crate::build::Environment::capture()).unwrap();
    let caller = Vars::from([(OsString::from("HOME"), OsString::from("/"))]);
    let mut folder = Folder::new(
        Vec::new(),
        Duration::from_secs(10),
        Cache::default(),
        Inherited::new(&caller),
    );
    let words: Vec<String> = emulation.iter().map(|word| (*word).to_string()).collect();
    reads_alike(&zsh, &words, text, &mut folder)
}

#[test]
fn text_is_read_alike_when_zsh_makes_one_function_of_it_under_both_emulations() {
    let profile = "append () {\n  case \":$PATH:\" in\n    *:\"$1\":*) ;;\n    *) PATH=\"${PATH:+$PATH:}$1\"\n  esac\n}\nfor f in /etc/profile.d/*.sh; do\n  test -r \"$f\" && . \"$f\"\ndone\n! true\nexport LANG=${LANG:-C}\n";
    for emulation in [&["sh"][..], &["ksh"], &["csh"], &["-R", "sh"], &["bash"]] {
        assert!(alike(emulation, profile), "{emulation:?}");
    }
    assert!(alike(&["sh"], "# a comment\n"));

    assert!(!alike(&["sh"], "{ print braces }\n"));
    assert!(alike(&["ksh"], "{ print braces }\n"));
    assert!(!alike(&["sh"], "for x in a b; print $x\n"));
    assert!(!alike(&["sh"], "print *(N)\n"));
    assert!(!alike(&["ksh"], "case x in (a|b) print y;; esac\n"));
    assert!(alike(
        &["sh", "+o", "shglob"],
        "case x in (a|b) print y;; esac\n"
    ));
    assert!(!alike(&["sh"], "if then fi )\n"));
    assert!(!alike(&["sh"], "echo \\{ }\n"));
    assert!(!alike(&["nosuch", "-o", "nosuchoption"], "true\n"));
    assert!(!alike(&["sh"], &"x=1\n".repeat(LONGEST_READ / 4 + 1)));
}

#[test]
fn asking_how_text_is_read_runs_none_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let ran = dir.path().join("ran");
    let escapes = [
        format!("print ran > {}\n", ran.display()),
        format!("}}\nprint ran > {}\n{{\n", ran.display()),
        format!("x=$(print ran > {0}) y=`print ran > {0}`\n", ran.display()),
        format!("}}; print ran > {}; {{\n", ran.display()),
    ];
    for text in &escapes {
        for emulation in [&["sh"][..], &["csh"]] {
            alike(emulation, text);
            assert!(!ran.exists(), "{text}");
        }
    }
    assert!(alike(&["sh"], &escapes[0]));
    assert!(!alike(&["sh"], &escapes[1]));
}
