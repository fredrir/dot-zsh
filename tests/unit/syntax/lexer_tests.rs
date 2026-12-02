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
            ("p", false),
            ("q", false),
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
