use super::*;

fn command_words(text: &str) -> Vec<(&str, bool)> {
    words(text)
        .unwrap()
        .into_iter()
        .filter(|word| !word.function)
        .map(|word| (&text[word.range], word.command))
        .collect()
}

#[test]
fn command_position_follows_zsh() {
    assert_eq!(
        command_words("a | b && c; d & e"),
        [
            ("a", true),
            ("b", true),
            ("c", true),
            ("d", true),
            ("e", true)
        ]
    );
    assert_eq!(
        command_words("if a; then b x; fi; ! c; time d; nocorrect e; coproc f"),
        [
            ("a", true),
            ("b", true),
            ("x", false),
            ("c", true),
            ("d", true),
            ("e", true),
            ("f", true)
        ]
    );
    assert_eq!(
        command_words("command a; builtin b; noglob c; exec d"),
        [
            ("command", true),
            ("a", false),
            ("builtin", true),
            ("b", false),
            ("noglob", true),
            ("c", false),
            ("exec", true),
            ("d", false)
        ]
    );
    assert_eq!(command_words("X=1 a > out b"), [("a", true), ("b", false)]);
    assert_eq!(
        command_words("f() { a; }; function g { b }; () { c }"),
        [("a", true), ("b", true), ("c", true)]
    );
    let named: Vec<bool> = words("f () { a }")
        .unwrap()
        .iter()
        .map(|word| word.function)
        .collect();
    assert_eq!(named, [true, false]);
    assert_eq!(
        command_words("for x in a b; do c; done; case $y in (p|q) d ;; r) e ;; esac"),
        [
            ("a", false),
            ("b", false),
            ("c", true),
            ("$y", false),
            ("d", true),
            ("r", false),
            ("e", true)
        ]
    );
    assert_eq!(
        command_words("[[ a == b ]] && c $(d) \"e\" 'f' `g`"),
        [
            ("a", false),
            ("==", false),
            ("b", false),
            ("c", true),
            ("$(d)", false),
            ("\"e\"", false),
            ("'f'", false),
            ("`g`", false)
        ]
    );
    assert_eq!(
        command_words("cat <<EOF\nnot words\nEOF\nb"),
        [("cat", true), ("b", true)]
    );
    assert_eq!(
        command_words("(( x++ )) && a; repeat 2 do b; done"),
        [("a", true), ("b", true)]
    );
}

#[test]
fn quoted_words_are_not_plain() {
    let plain: Vec<bool> = words("a \\b 'c' d\"\" e$f g*")
        .unwrap()
        .into_iter()
        .map(|word| word.plain)
        .collect();
    assert_eq!(plain, [true, false, false, false, false, false]);
    assert!(words("print 'unterminated").is_none());
}

fn commands(text: &str) -> Vec<&str> {
    command_words(text)
        .into_iter()
        .filter(|(_, command)| *command)
        .map(|(word, _)| word)
        .collect()
}

#[test]
fn double_parens_are_arithmetic_only_when_zsh_reads_them_so() {
    for (text, expected) in [
        ("((a) && b)", &["a", "b"][..]),
        ("(( a )) && b", &["b"]),
        ("((a) )", &["a"]),
        ("((a) || (b))", &["a", "b"]),
        ("((a) && (b)) && c", &["a", "b", "c"]),
        ("((echo \"a b\") && c)", &["echo", "c"]),
        ("((cd /tmp) ) && b", &["cd", "b"]),
        ("(((a)) && b)", &["b"]),
        ("((( a ))) && c", &["c"]),
        ("(( a[1] )) && b", &["b"]),
        ("(( a] )) && b", &["a]", "b"]),
        ("(( a \\) )) && b", &["b"]),
        ("(( a \\( )) && b", &["a", "b"]),
        ("(( \"a)\" )) && b", &["\"a)\"", "b"]),
        ("(( \"(\" )) && b", &["\"(\"", "b"]),
        ("(( 'a)' )) && b", &["'a)'", "b"]),
        ("(( ')' + 1 )) && b", &["')'", "b"]),
        ("(( $')' )) && b", &["$')'", "b"]),
        ("(( $(echo ')') )) && b", &["b"]),
        ("(( x = $((1)) )) && b", &["b"]),
        ("(( ${x:-)} )) && b", &["b"]),
        ("(( ${x:-\"}\"} )) && b", &["b"]),
        ("(( \"${x:-)}\" )) && b", &["b"]),
        ("(( ${x:-'}'} )) && b", &["b"]),
        ("(( ${x:-\\}} )) && b", &["b"]),
        ("(( ${x//\\)/y} )) && b", &["b"]),
        ("(( `echo )` )) && b", &["`echo )`", "b"]),
        ("(( `echo ')'` )) && b", &["`echo ')'`", "b"]),
        ("(( $[1] )) && b", &["b"]),
        ("for ((i = 0; i < 3; i++)) do x; done", &["x"]),
    ] {
        assert_eq!(commands(text), expected, "{text}");
    }
    assert!(words("((a").is_none());
    assert!(words("(( $(a ) && b").is_none());
}

#[test]
fn case_patterns_keep_their_groups() {
    let text = "case $x in\n  ((a|b)_pw) c ;;\n  (#i)*url*) d ;;\n  (e|f)g) h ;;\n  (p) q ;;\n  ((r)) s ;;\nesac\n";
    assert_eq!(commands(text), ["c", "d", "h", "q", "s"]);
}

#[test]
fn declarations_are_reserved_words() {
    assert_eq!(commands("local x; typeset -a y; z"), ["z"]);
}

#[test]
fn triple_parens_zsh_reads_as_a_subshell_open_one() {
    let text = "if ((( a )) && [[ b ]]) ||\n  ((( ! a )) && c); then :; fi\n(((x + 1) * 2 > 3)) && d\n((( ! a ))) && e\n";
    let commands: Vec<&str> = command_words(text)
        .into_iter()
        .filter(|(_, command)| *command)
        .map(|(word, _)| word)
        .collect();
    assert_eq!(commands, ["c", ":", "d", "e"]);
}

#[test]
fn only_bare_case_patterns_are_words_aliases_reach() {
    let text =
        "case $x in\n  (G|q) a ;;\n  G|q) b ;;\n  q|(G)) c ;;\n  ( G ) d ;;\n  q | G) e ;;\nesac\n";
    let patterns: Vec<&str> = command_words(text)
        .into_iter()
        .filter(|(_, command)| !command)
        .map(|(word, _)| word)
        .collect();
    assert_eq!(patterns, ["$x", "G", "q", "q", "q", "G"]);
}
