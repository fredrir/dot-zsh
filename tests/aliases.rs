#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

use std::fs;
use std::path::Path;

mod support;

use support::{Bin, Ran, UTILS, tree_pairs};

const RC: &str = r#"# dot-zsh: omit
if [[ -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.zsh ]]; then
  source $HOME/.cache/build/zshrc.zsh
  return
fi
source "$CONF/utils.zsh"
source "$CONF/aliases.zsh"
source "$CONF/late.zsh"
source "$CONF/use.zsh"
"#;

const ALIASES: &str = r"alias grep='grep --color=auto'
alias ls='ls -F'
alias ll='ls -l'
alias e='print -r -- E '
alias q='print -r -- Q'
alias -s txt='print -r -- TXT'
alias gone='print -r -- GONE'
";

const USE: &str = r#"f_grep() { grep -q x "$@" }
f_chain() { ll; e q; e ll }
f_suffix() { notes.txt }
f_quoted() { \grep x; 'ls'; command grep y }
if grep -q inner "$CONF/inner.zsh"; then
  source "$CONF/inner.zsh"
fi
alias x='print -r -- X'; f_same_line() { x }
setopt no_aliases
f_off() { ll }
setopt aliases
f_on() { ll }
unalias gone
f_removed() { gone }
f_late() { late }
"#;

const DUMP: &str =
    r#"for f in ${(ok)functions[(I)f_*]}; do print -r -- "$f: ${functions[$f]}"; done"#;

fn fixture() -> tempfile::TempDir {
    tree_pairs(&[
        (
            "config.toml",
            "output = \".cache/build\"\nambient = [\"HOME\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\nenv = [\"zsh/env.zsh\"]\n\n[defer]\nfiles = [\"zsh/late.zsh\"]\n",
        ),
        ("zsh/env.zsh", "export CONF=\"$HOME/zsh\"\n"),
        ("zsh/rc.zsh", RC),
        ("zsh/utils.zsh", UTILS),
        ("zsh/aliases.zsh", ALIASES),
        ("zsh/late.zsh", "alias late='print -r -- LATE'\n"),
        ("zsh/use.zsh", USE),
        ("zsh/inner.zsh", "# inner\nf_inner() { ll; grep z }\n"),
    ])
}

fn build(root: &Path) -> Ran {
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .home(root)
        .env("PATH", "/usr/bin:/bin")
        .run()
}

fn functions(root: &Path, bundle: bool) -> String {
    shell(root, bundle, None, DUMP)
}

fn shell(root: &Path, bundle: bool, terminal: Option<&str>, script: &str) -> String {
    let ran = run(root, bundle, terminal, script);
    assert!(ran.success(), "{ran:?}");
    ran.stdout
}

fn run(root: &Path, bundle: bool, terminal: Option<&str>, script: &str) -> Ran {
    let mut command = Bin::new("zsh")
        .args([
            "-fc",
            &format!("source zsh/env.zsh; source zsh/rc.zsh; {script}"),
        ])
        .current_dir(root)
        .home(root)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("TERM_PROGRAM");
    if let Some(terminal) = terminal {
        command = command.env("TERM_PROGRAM", terminal);
    }
    if !bundle {
        command = command.env("NO_BUNDLE", "1");
    }
    command.run()
}

fn unquoted(text: &str) -> String {
    let bytes = text.as_bytes();
    text.char_indices()
        .filter(|(index, character)| {
            let starts = *index == 0 || b" \t\n;|&({".contains(&bytes[index - 1]);
            let plain = bytes
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_alphanumeric() || *next == b'_');
            !(*character == '\\' && starts && plain)
        })
        .map(|(_, character)| character)
        .collect()
}

#[test]
fn a_bundle_from_wordcode_or_read_as_text_expands_aliases_as_the_sources() {
    let root = fixture();
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = root.path().join(".cache/build/zshrc.zsh");
    let text = fs::read_to_string(&bundle).unwrap();
    assert!(text.contains("__dz_defer_1() {"), "{text}");
    assert!(
        text.contains("f_grep() { grep --color=auto -q x \"$@\" }"),
        "{text}"
    );
    assert!(text.contains("if grep --color=auto -q inner"), "{text}");

    let sources = functions(root.path(), false);
    assert!(
        sources.contains("f_chain: \tls -F -l\n\tprint -r -- E print -r -- Q\n"),
        "{sources}"
    );
    assert!(
        sources.contains("f_late: \tprint -r -- LATE\n"),
        "{sources}"
    );
    let wordcode = functions(root.path(), true);
    assert_eq!(unquoted(&wordcode), unquoted(&sources));

    let compiled = bundle.with_extension("zsh.zwc");
    fs::remove_file(&compiled).unwrap();
    let read_as_text = functions(root.path(), true);
    assert_eq!(read_as_text, wordcode);
}

#[test]
fn a_function_named_after_an_alias_removed_before_it_is_defined_read_as_text_too() {
    let root = fixture();
    let aliases = root.path().join("zsh/aliases.zsh");
    let text = fs::read_to_string(&aliases).unwrap() + "alias gx='print -r -- aliased'\n";
    fs::write(&aliases, text).unwrap();
    let use_file = root.path().join("zsh/use.zsh");
    let text =
        fs::read_to_string(&use_file).unwrap() + "unalias gx\ngx() { print -r -- function }\n";
    fs::write(&use_file, text).unwrap();
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");

    let sources = run(root.path(), false, None, "gx");
    let wordcode = run(root.path(), true, None, "gx");
    fs::remove_file(root.path().join(".cache/build/zshrc.zsh.zwc")).unwrap();
    let read_as_text = run(root.path(), true, None, "gx");
    for ran in [sources, wordcode, read_as_text] {
        assert_eq!(ran.stdout, "function\n", "{ran:?}");
        assert!(ran.stderr.is_empty(), "{ran:?}");
    }
}

#[test]
fn a_statement_whose_alias_differs_between_paths_is_parsed_when_it_runs_or_reported() {
    let root = fixture();
    let use_file = root.path().join("zsh/use.zsh");
    let text = fs::read_to_string(&use_file).unwrap()
        + "if (( RANDOM % 2 )); then alias maybe='print -r -- yes'; fi\nf_maybe() { maybe }\n\
           named() { alias \"$1\"=\"print -r -- $2\" }\nnamed by_arg ARG\nf_by_arg() { by_arg }\n\
           f_zero() { maybe; print -r -- $0 }\n";
    fs::write(&use_file, text).unwrap();
    let built = build(root.path());
    assert!(
        built
            .stderr
            .contains("zsh/use.zsh:21: alias maybe: not known on every path; not expanded"),
        "{built:?}"
    );
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(
        bundle.contains("\\builtin eval '{ f_maybe() { maybe }\n} always"),
        "{bundle}"
    );
    assert!(
        bundle.contains("\nf_by_arg() { print -r -- ARG }\n"),
        "{bundle}"
    );
    assert!(
        bundle.contains("\nf_zero() { maybe; print -r -- $0 }"),
        "{bundle}"
    );
}

const PATHS_RC: &str = r#"# dot-zsh: omit
if [[ -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.zsh ]]; then
  source $HOME/.cache/build/zshrc.zsh
  return
fi
source "$CONF/utils.zsh"
source "$CONF/aliases.zsh"
source "$CONF/late.zsh"
source "$CONF/use.zsh"
"#;

fn paths_fixture(late: &str, use_file: &str) -> tempfile::TempDir {
    tree_pairs(&[
        (
            "config.toml",
            "output = \".cache/build\"\nambient = [\"HOME\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\nenv = [\"zsh/env.zsh\"]\n\n[defer]\nfiles = [\"zsh/late.zsh\"]\n",
        ),
        ("zsh/env.zsh", "export CONF=\"$HOME/zsh\"\n"),
        ("zsh/rc.zsh", PATHS_RC),
        ("zsh/utils.zsh", UTILS),
        (
            "zsh/aliases.zsh",
            "[[ $TERM_PROGRAM == vscode ]] && return 0\nalias grep='grep --color=auto'\nalias ll='ls -l'\n",
        ),
        ("zsh/late.zsh", late),
        ("zsh/use.zsh", use_file),
    ])
}

#[test]
fn a_function_using_an_alias_set_on_one_path_matches_the_sources_on_both() {
    let root = paths_fixture(
        "alias late='print -r -- LATE'\n",
        "f_grep() { grep -q x \"$@\" }\nf_ll() { ll }\nf_plain() { print -r -- plain }\n",
    );
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = root.path().join(".cache/build/zshrc.zsh");
    let text = fs::read_to_string(&bundle).unwrap();
    assert!(
        text.contains("\\builtin eval '{ f_grep() { grep -q x \"$@\" }\n} always"),
        "{text}"
    );
    assert!(
        text.contains("\\builtin eval '{ f_ll() { ll }\n} always"),
        "{text}"
    );
    assert!(text.contains("\nf_plain() { print -r -- plain }"), "{text}");
    assert!(text.contains("__dz_defer_1() {"), "{text}");

    let typed = shell(root.path(), true, None, "type f_ll");
    let origin = root.path().join("zsh/use.zsh");
    assert_eq!(
        typed,
        format!("f_ll is a shell function from {}:2\n", origin.display())
    );

    let paths = [None, Some("vscode")];
    let sources: Vec<String> = paths
        .iter()
        .map(|terminal| shell(root.path(), false, *terminal, DUMP))
        .collect();
    assert!(sources[0].contains("f_ll: \tls -l\n"), "{}", sources[0]);
    assert!(sources[1].contains("f_ll: \tll\n"), "{}", sources[1]);
    for (terminal, sources) in paths.iter().zip(&sources) {
        assert_eq!(
            &shell(root.path(), true, *terminal, DUMP),
            sources,
            "{terminal:?}"
        );
    }
    fs::remove_file(bundle.with_extension("zsh.zwc")).unwrap();
    for (terminal, sources) in paths.iter().zip(&sources) {
        assert_eq!(
            &shell(root.path(), true, *terminal, DUMP),
            sources,
            "text {terminal:?}"
        );
    }
}

#[test]
fn deferred_code_setting_an_alias_a_statement_parsed_when_it_runs_uses_stays_in_place() {
    let root = paths_fixture(
        "[[ $TERM_PROGRAM == vscode ]] || alias maybe='print -r -- MAYBE'\n",
        "f_maybe() { maybe }\n",
    );
    let built = build(root.path());
    let late = root.path().join("zsh/late.zsh");
    assert!(
        built.stderr.contains(&format!(
            "{}: alias maybe changed later; not deferred",
            late.display()
        )),
        "{built:?}"
    );
    let text = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(!text.contains("__dz_defer_"), "{text}");
    assert!(
        text.contains("\\builtin eval '{ f_maybe() { maybe }\n} always"),
        "{text}"
    );
    for terminal in [None, Some("vscode")] {
        assert_eq!(
            shell(root.path(), true, terminal, DUMP),
            shell(root.path(), false, terminal, DUMP),
            "{terminal:?}"
        );
    }
}

#[test]
fn a_statement_parsed_when_it_runs_stops_its_file_on_an_error_as_in_the_sources() {
    let root = paths_fixture(
        "alias late='print -r -- LATE'\n",
        "before=1\nll -d / >/dev/null 2>&1 && : $(( 1 / 0 ))\nstatement=$?\nafter=1\n",
    );
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = root.path().join(".cache/build/zshrc.zsh");
    let text = fs::read_to_string(&bundle).unwrap();
    assert!(
        text.contains("\\builtin eval '{ ll -d / >/dev/null 2>&1 && : $(( 1 / 0 ))\n} always")
            && text.contains("_dot_zsh_raise\n"),
        "{text}"
    );
    let report = r#"print -r -- "before=$before statement=${statement-unset} after=${after-unset} stopped=${_dot_zsh_stopped-unset}""#;
    let expected = [
        (None, "before=1 statement=unset after=unset stopped=unset\n"),
        (
            Some("vscode"),
            "before=1 statement=127 after=1 stopped=unset\n",
        ),
    ];
    for (terminal, report_text) in expected {
        assert_eq!(shell(root.path(), false, terminal, report), report_text);
        assert_eq!(shell(root.path(), true, terminal, report), report_text);
    }
    fs::remove_file(bundle.with_extension("zsh.zwc")).unwrap();
    for (terminal, report_text) in expected {
        assert_eq!(
            shell(root.path(), true, terminal, report),
            report_text,
            "text {terminal:?}"
        );
    }
}

#[test]
fn an_alias_left_unexpanded_in_a_loop_the_build_cannot_unroll_is_reported() {
    let root = paths_fixture(
        "alias late='print -r -- LATE'\n",
        "alias piped='ls -l | wc -l'\nfor file in \"$CONF/part.zsh\"; do\n  source $file\n  piped\n  exit\ndone\n",
    );
    fs::write(root.path().join("zsh/part.zsh"), "part=1\n").unwrap();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built.stderr.contains(
            "zsh/use.zsh:4: alias piped: value is not one command of plain words; not expanded"
        ),
        "{built:?}"
    );
}

#[test]
fn aliases_set_by_a_function_defined_in_code_that_never_runs_stay_known() {
    for use_file in [
        "alias lx='ls -x'\nnever=\nif [[ -n $never ]]; then\n  drop() { unalias lx }\nfi\ndrop 2>/dev/null\nf_lx() { lx }\n",
        "alias lx='ls -x'\nsource \"$CONF/early.zsh\"\ndrop 2>/dev/null\nf_lx() { lx }\n",
    ] {
        let root = paths_fixture("alias late='print -r -- LATE'\n", use_file);
        fs::write(
            root.path().join("zsh/early.zsh"),
            "return\ndrop() { unalias lx }\n",
        )
        .unwrap();
        let built = build(root.path());
        assert!(built.success() && built.stderr.is_empty(), "{built:?}");
        let text = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
        assert!(text.contains("\nf_lx() { ls -x }"), "{text}");
        assert_eq!(
            shell(root.path(), true, None, DUMP),
            shell(root.path(), false, None, DUMP)
        );
    }
}

#[test]
fn code_after_a_file_that_ends_the_shell_never_runs_in_any_file() {
    for (early, ends) in [
        ("exit\n", true),
        ("exec true\n", true),
        ("exec 3>/dev/null\n", false),
        ("coproc exit\n", false),
        ("( exit )\n", false),
    ] {
        let root = paths_fixture(
            "alias late='print -r -- LATE'\n",
            "alias lx='ls -x'\nsource \"$CONF/nest.zsh\"\nf_lx() { lx }\n",
        );
        fs::write(
            root.path().join("zsh/nest.zsh"),
            "source \"$CONF/early.zsh\"\nalias lx='ls -1'\n",
        )
        .unwrap();
        fs::write(root.path().join("zsh/early.zsh"), early).unwrap();
        let built = build(root.path());
        let kept = built
            .stderr
            .lines()
            .all(|line| line.ends_with("zsh/late.zsh: the shell may end later; not deferred"));
        assert!(
            built.success() && (built.stderr.is_empty() || (ends && kept)),
            "{early}: {built:?}"
        );
        let text = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
        assert_eq!(!text.contains("f_lx() { ls -1 }"), ends, "{early}: {text}");
        assert_eq!(
            shell(root.path(), true, None, DUMP),
            shell(root.path(), false, None, DUMP),
            "{early}"
        );
    }
}

#[test]
fn a_statement_in_an_unrolled_loop_is_reported_at_its_own_line() {
    let root = paths_fixture(
        "alias late='print -r -- LATE'\n",
        "if (( RANDOM % 2 )); then alias maybe='print -r -- yes'; fi\nfor part in \"$CONF/late.zsh\"; do\n  source $part\n  maybe\ndone\n",
    );
    let built = build(root.path());
    assert!(
        built
            .stderr
            .contains("zsh/use.zsh:4: alias maybe: not known on every path; not expanded"),
        "{built:?}"
    );
}

#[test]
fn quoted_alias_commands_in_a_function_change_aliases_when_it_is_called() {
    for unalias in ["'unalias'", "\\unalias", "\"unalias\""] {
        let use_file = format!(
            "alias lx='ls -x'\ndrop() {{ alias other=x; {unalias} lx }}\ndrop\nf_lx() {{ lx }}\n"
        );
        let root = paths_fixture("alias late='print -r -- LATE'\n", &use_file);
        let built = build(root.path());
        assert!(built.success(), "{built:?}");
        let text = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
        assert!(!text.contains("f_lx() { ls -x }"), "{unalias}: {text}");
        assert_eq!(
            shell(root.path(), true, None, DUMP),
            shell(root.path(), false, None, DUMP)
        );
    }
}

#[test]
fn an_alias_name_ends_at_the_first_equals_sign_after_quote_removal() {
    for define in [
        "alias 'lx=print -r -- a'=b\n",
        "set_lx() { alias \"$1=print -r -- a\"=b }\nset_lx lx\n",
        "time alias 'lx=print -r -- a'=b 2>/dev/null\n",
        "alias \"lx=print -r -- $NOPE\"=b\n",
    ] {
        let use_file = format!("alias lx='ls -1'\n{define}f_lx() {{ lx }}\n");
        let root = paths_fixture("alias late='print -r -- LATE'\n", &use_file);
        let built = build(root.path());
        assert!(built.success(), "{built:?}");
        let text = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
        assert!(!text.contains("f_lx() { ls -1 }"), "{define}: {text}");
        assert_eq!(
            shell(root.path(), true, None, DUMP),
            shell(root.path(), false, None, DUMP),
            "{define}"
        );
    }
}

#[test]
fn a_removed_function_no_longer_changes_aliases_when_called() {
    for removal in ["unfunction drop", "unset -f drop"] {
        let use_file = format!(
            "alias lx='ls -x'\ndrop() {{ unalias lx }}\n{removal}\ndrop 2>/dev/null\nf_lx() {{ lx }}\n"
        );
        let root = paths_fixture("alias late='print -r -- LATE'\n", &use_file);
        let built = build(root.path());
        assert!(built.success() && built.stderr.is_empty(), "{built:?}");
        let text = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
        assert!(text.contains("\nf_lx() { ls -x }"), "{removal}: {text}");
        assert_eq!(
            shell(root.path(), true, None, DUMP),
            shell(root.path(), false, None, DUMP)
        );
    }
}

#[test]
fn an_alias_set_before_a_return_that_never_runs_stays_known() {
    let root = paths_fixture(
        "alias late='print -r -- LATE'\n",
        "alias lx='ls -x'\nsource \"$CONF/exits.zsh\"\nf_lx() { lx }\n",
    );
    fs::write(
        root.path().join("zsh/exits.zsh"),
        "return\nalias lx='ls -1'; return\n",
    )
    .unwrap();
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let text = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(text.contains("\nf_lx() { ls -x }"), "{text}");
    assert_eq!(
        shell(root.path(), true, None, DUMP),
        shell(root.path(), false, None, DUMP)
    );
}

#[test]
fn an_expansion_zsh_reads_otherwise_is_left_and_the_rest_are_kept_as_asked_alone() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/use.zsh"),
        "f_first() { ll }\nf_always() { { ll } always { ll } }\nf_last() { e ll; grep x }\n",
    )
    .unwrap();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert_eq!(
        built.stderr.lines().collect::<Vec<_>>(),
        [format!(
            "dot-zsh: {}: aliases: zsh reads the expansion otherwise; not expanded",
            root.path().join("zsh/use.zsh:2").display()
        )]
    );
    let text = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(text.contains("f_first() { ls -F -l }"), "{text}");
    assert!(
        text.contains("f_always() { { ll } always { ll } }"),
        "{text}"
    );
    assert!(
        text.contains("f_last() { print -r -- E  ls -F -l; grep --color=auto x }"),
        "{text}"
    );
    let expanded = |bundle| {
        let functions = functions(root.path(), bundle);
        let (_, rest) = functions.split_once("f_first: ").unwrap();
        unquoted(rest)
    };
    assert_eq!(expanded(true), expanded(false));

    let kept = fs::read_to_string(root.path().join(".cache/build/commands.json")).unwrap();
    let kept: serde_json::Value = serde_json::from_str(&kept).unwrap();
    let checks: Vec<&serde_json::Value> = kept
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["key"]["argv"][1] == "alias-expansion")
        .map(|entry| &entry["outcome"])
        .collect();
    let same = checks.iter().filter(|outcome| outcome["Ok"] == "same\n");
    assert_eq!((checks.len(), same.count()), (3, 2), "{checks:?}");
    let other = checks.iter().find_map(|outcome| outcome["Err"].as_str());
    assert!(
        other.is_some_and(|text| text.ends_with(": exit status: 1")),
        "{checks:?}"
    );

    let again = build(root.path());
    assert!(again.stdout.contains("  current  "), "{again:?}");
    assert_eq!(again.stderr, built.stderr);
}
