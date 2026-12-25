use super::*;
use crate::syntax::script::parse;

fn sites(text: &str) -> Option<Vec<(Option<usize>, Option<String>)>> {
    returns(&parse(text).unwrap().lists).map(|found| {
        found
            .into_iter()
            .map(|site| (site.depth, site.argument))
            .collect()
    })
}

#[test]
fn returns_are_tagged_by_scope_and_loop_depth() {
    let text = "[[ -o i ]] || return 0\nf() { return 1 }\nfor x in a; do\n  return\ndone\n";
    assert_eq!(
        sites(text),
        Some(vec![
            (Some(0), Some("0".into())),
            (None, Some("1".into())),
            (Some(1), None)
        ])
    );
}

#[test]
fn a_return_in_a_subshell_cannot_be_rewritten() {
    assert_eq!(sites("( return 1 )"), None);
    assert_eq!(
        file_returns(&parse("f() { ( return 1 ) }").unwrap().lists),
        Some(0)
    );
}

#[test]
fn fingerprints_ignore_layout_and_comments() {
    let a = parse("f() {\n  # note\n  print x\n}").unwrap();
    let b = parse("f() { print x }").unwrap();
    let c = parse("f() { print y }").unwrap();
    let fingerprint_of = |program: &crate::syntax::Program| match sole(&program.lists[0]) {
        Some(Command::Function(node)) => node.fingerprint(),
        _ => panic!("function expected"),
    };
    assert_eq!(fingerprint_of(&a), fingerprint_of(&b));
    assert_ne!(fingerprint_of(&b), fingerprint_of(&c));
}

#[test]
fn defined_names_skip_nested_and_anonymous_functions() {
    let program = parse("a() { b() { : } }\nif true; then function c { : }; fi\n() { : }").unwrap();
    assert_eq!(
        function_names(&program.lists),
        vec!["a".to_string(), "c".to_string()]
    );
}

#[test]
fn declared_names_are_found_in_unparsed_code() {
    let text = "  fzf-file-widget() {\nfunction __fzf_select {\nx=1 # () {\nfoo bar() {\n";
    assert_eq!(
        declared_names(text),
        vec!["fzf-file-widget".to_string(), "__fzf_select".to_string()]
    );
}

#[test]
fn command_tests_name_one_plain_command() {
    assert_eq!(
        command_test(" $+commands[ack-grep] "),
        Some(("ack-grep", false))
    );
    assert_eq!(command_test("${+commands[less]}"), Some(("less", false)));
    assert_eq!(command_test(" ! $+commands[gh] "), Some(("gh", true)));
    assert_eq!(command_test("!${+commands[fzf]}"), Some(("fzf", true)));
    for other in [
        "$+commands[$1]",
        "$+commands[a/b]",
        "$+commands[@]",
        "$+commands[x] && $+commands[y]",
        "${+commands[x]",
        "$+functions[x]",
        "! ! $+commands[x]",
    ] {
        assert_eq!(command_test(other), None, "{other}");
    }
}

#[test]
fn command_tests_read_the_parsed_arithmetic() {
    let program = parse("(( ! ${+commands[fzf]} ))").unwrap();
    let Some(Command::Arith(expr)) = sole(&program.lists[0]) else {
        panic!("arithmetic expected");
    };
    assert_eq!(command_test(expr.text()), Some(("fzf", true)));
}

#[test]
fn only_a_lasting_emulation_other_than_zsh_changes_it() {
    let changes =
        |text: &str, in_function| changes_emulation_in(&parse(text).unwrap().lists, in_function);
    for text in [
        "emulate",
        "emulate zsh",
        "emulate -R zsh -o kshglob",
        "emulate sh -c true",
        "f() { emulate -L sh }",
        "( emulate sh )",
    ] {
        assert!(!changes(text, false), "{text}");
    }
    for text in [
        "emulate sh",
        "emulate -L sh",
        "emulate -o kshglob sh",
        "'builtin' 'emulate' 'ksh'",
        "f() { emulate sh }",
        "eval 'emulate sh'",
        "emulate $mode",
    ] {
        assert!(changes(text, false), "{text}");
    }
    assert!(!changes("emulate -L sh", true));
}

#[test]
fn option_changes_are_found_outside_nested_functions() {
    let sets = |text: &str| sets_options(&parse(text).unwrap().lists);
    for text in [
        "setopt shglob",
        "if x; then unsetopt aliases; fi",
        "options[aliases]=off",
        "builtin emulate zsh",
    ] {
        assert!(sets(text), "{text}");
    }
    assert!(!sets("f() { setopt shglob }"));
    assert!(!sets("print setopt"));
}

#[test]
fn a_status_is_read_before_any_function_body() {
    let first = |text: &str| parse(text).unwrap().lists.remove(0);
    for text in [
        "print $?",
        "x=${?}",
        "return",
        "builtin exit",
        "print $status",
        "(( pipestatus[1] ))",
    ] {
        assert!(reads_status(&first(text)), "{text}");
    }
    for text in ["return 1", "f() { local s=$? }", "print ok"] {
        assert!(!reads_status(&first(text)), "{text}");
    }
}

#[test]
fn top_level_text_leaves_out_function_bodies() {
    let lists = parse("print $funcstack\nf() { print $LINENO }")
        .unwrap()
        .lists;
    let text = top_level_text(&lists);
    assert!(text.contains("$funcstack"), "{text}");
    assert!(text.contains('f'), "{text}");
    assert!(!text.contains("LINENO"), "{text}");
}

#[test]
fn anonymous_functions_run_where_they_stand() {
    let text = top_level_text(&parse("() { print $LINENO } $funcstack").unwrap().lists);
    assert!(text.contains("LINENO"), "{text}");
    assert!(text.contains("$funcstack"), "{text}");
    let first = |text: &str| parse(text).unwrap().lists.remove(0);
    assert!(reads_status(&first("() { print $? }")));
    assert!(reads_status(&first("() { : } $status")));
}

#[test]
fn timed_commands_run_in_the_shell() {
    let lists = parse("time source x").unwrap().lists;
    assert!(runs(&lists, &["source"]));
    assert_eq!(
        sites("time return 1"),
        Some(vec![(Some(0), Some("1".into()))])
    );
}

#[test]
fn returns_carry_the_span_a_rewrite_replaces() {
    let text = "x=1\n[[ a ]] || builtin return 2 # done\n";
    let found = returns(&parse(text).unwrap().lists).unwrap();
    let spans: Vec<&str> = found.iter().map(|site| &text[site.range.clone()]).collect();
    assert_eq!(spans, ["return 2"]);
}

#[test]
fn replacements_reach_only_function_bodies() {
    let lists = parse("eval x\nf() { eval x; if true; then eval x; fi }")
        .unwrap()
        .lists;
    let block = || Command::Group(parse("y").unwrap());
    let replaced = crate::syntax::replace_in_functions(&lists, &|simple| {
        (words(simple) == ["eval", "x"]).then(block)
    });
    let expected = parse("eval x\nf() { { y }; if true; then { y }; fi }")
        .unwrap()
        .lists;
    assert_eq!(replaced.len(), expected.len());
    for (left, right) in replaced.iter().zip(&expected) {
        assert!(crate::syntax::same_shape(
            std::slice::from_ref(left),
            std::slice::from_ref(right)
        ));
    }
}

#[test]
fn precommand_modifiers_lead_to_the_command_they_run() {
    let lists = |text: &str| parse(text).unwrap().lists;
    let first = |text: &str| match sole(&lists(text)[0]) {
        Some(Command::Simple(simple)) => command_words(simple),
        _ => panic!("simple command expected"),
    };
    assert_eq!(first("- noglob \\builtin 'local' x"), ["local", "x"]);
    assert_eq!(first("nocorrect noglob ls *"), ["ls", "*"]);
    assert_eq!(first("x=1 nocorrect ls"), ["ls"]);
    assert_eq!(first("command -v ls"), ["command", "-v", "ls"]);
    assert_eq!(first("exec zsh"), ["exec", "zsh"]);
    assert_eq!(first("'nocorrect' ls"), ["nocorrect", "ls"]);
    assert!(sets_options(&lists("builtin noglob setopt extendedglob")));
}

#[test]
fn returns_are_found_behind_modifiers_and_quotes() {
    assert_eq!(
        sites("builtin return 1"),
        Some(vec![(Some(0), Some("1".into()))])
    );
    assert_eq!(sites("\"return\""), Some(vec![(Some(0), None)]));
    assert_eq!(sites("( noglob return )"), None);
    assert_eq!(
        sites("( f() { return 1 } )"),
        Some(vec![(None, Some("1".into()))])
    );
}

#[test]
fn builtins_run_by_statements_are_command_words() {
    let runs = |text: &str, builtin: &str| runs(&parse(text).unwrap().lists, &[builtin]);
    for (text, builtin) in [
        ("f || return", "return"),
        ("f && builtin exit 1", "exit"),
        ("if a; then 'break'; fi", "break"),
        ("f || ( continue )", "continue"),
        ("eval 'return 1'", "return"),
    ] {
        assert!(runs(text, builtin), "{text}");
    }
    for (text, builtin) in [
        ("print return", "return"),
        ("g() { return 1 }", "return"),
        ("() { exit }", "exit"),
        ("x=$(exit 1)", "exit"),
    ] {
        assert!(!runs(text, builtin), "{text}");
    }
}

#[test]
fn an_option_has_one_name_however_it_is_spelled() {
    for (word, option, on) in [
        ("PROMPT_SUBST", "promptsubst", true),
        ("no_prompt_subst", "promptsubst", false),
        ("promptvars", "promptsubst", true),
        ("nopromptvars", "promptsubst", false),
        ("brace_expand", "ignorebraces", false),
        ("nobraceexpand", "ignorebraces", true),
        ("nomatch", "nomatch", true),
        ("NO_NOMATCH", "nomatch", false),
        ("notify", "notify", true),
        ("nonotify", "notify", false),
        ("track_all", "hashcmds", true),
        ("log", "histnofunctions", false),
    ] {
        assert_eq!(option_sense(word), (option.to_string(), on), "{word}");
    }
}

#[test]
fn local_options_are_on_when_zsh_leaves_them_on() {
    let local = |text: &str| sets_local_options(&parse(text).unwrap().lists);
    for text in [
        "emulate -L zsh",
        "emulate -LR zsh -o no_multibyte",
        "builtin emulate -R -L zsh",
        "emulate zsh -o localoptions",
        "'setopt' local_options extendedglob",
        "setopt -o localoptions",
        "unsetopt nolocaloptions",
        "set -o localoptions",
        "options[localoptions]=on",
        "{ setopt localoptions } always { : }",
    ] {
        assert!(local(text), "{text}");
    }
    for text in [
        "emulate -L",
        "emulate -- -L zsh",
        "emulate -lL zsh",
        "emulate zsh -L",
        "setopt localoptions; emulate zsh",
        "setopt localoptions; unsetopt localoptions",
        "setopt nolocaloptions",
        "setopt localtraps",
        "options[localoptions]=off",
        "[[ -n $x ]] && setopt localoptions",
        "if x; then setopt localoptions; fi",
        "f() { setopt localoptions }",
    ] {
        assert!(!local(text), "{text}");
    }
}
