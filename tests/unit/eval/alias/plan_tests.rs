use super::*;
use crate::eval::alias::Kind;
use crate::syntax::lexer::words;

fn table(
    aliases: &[(&str, &str)],
    globals: &[(&str, &str)],
    suffixes: &[(&str, &str)],
) -> (Table, Seen) {
    let mut table = Table::default();
    for (kind, pairs) in [
        (Kind::Regular, aliases),
        (Kind::Global, globals),
        (Kind::Suffix, suffixes),
    ] {
        for (name, text) in pairs {
            table.define(kind, name, Some(text.to_string()));
        }
    }
    let seen = Seen::from_table(&table);
    (table, seen)
}

fn expanded(text: &str, table: &Table, seen: &Seen) -> Result<(String, String), Left> {
    let found = plan(text, &words(text).unwrap(), table, seen)?;
    Ok((apply(text, &found, false), apply(text, &found, true)))
}

#[test]
fn aliases_expand_as_zsh_reads_them() {
    let (table, seen) = table(
        &[
            ("grep", "grep --color=auto"),
            ("ls", "ls -G"),
            ("ll", "ls -l"),
            ("e", "print E "),
            ("q", "print Q"),
        ],
        &[("G", "wc -l")],
        &[("txt", "less")],
    );
    let expand = |text| expanded(text, &table, &seen).unwrap();
    assert_eq!(
        expand("grep x"),
        ("grep --color=auto x".into(), "\\grep --color=auto x".into())
    );
    assert_eq!(expand("ll"), ("ls -G -l".into(), "\\ls -G -l".into()));
    assert_eq!(
        expand("e q"),
        ("print E  print Q".into(), "print E  print Q".into())
    );
    assert_eq!(
        expand("print q G"),
        ("print q wc -l".into(), "print q wc -l".into())
    );
    assert_eq!(
        expand("notes.txt"),
        ("less notes.txt".into(), "less notes.txt".into())
    );
    assert_eq!(
        expand("command grep x"),
        ("command grep x".into(), "command grep x".into())
    );
    assert_eq!(
        expand("\\grep x; 'grep' y"),
        ("\\grep x; 'grep' y".into(), "\\grep x; 'grep' y".into())
    );
}

#[test]
fn a_word_an_alias_from_before_the_bundle_could_expand_is_quoted() {
    let (mut table, _) = table(&[("x", "print X")], &[("y", "why")], &[]);
    let seen = Seen::from_table(&table);
    table.remove(false, "x");
    table.remove(false, "y");
    let (expanded, protected) = expanded("x; print x", &table, &seen).unwrap();
    assert_eq!(
        (expanded.as_str(), protected.as_str()),
        ("x; print x", "\\x; print x")
    );
    assert_eq!(expanded_protected("print y", &table, &seen), "print \\y");
    table.define(Kind::Global, "z", Some("zed".into()));
    table.remove(false, "z");
    assert_eq!(expanded_protected("print z", &table, &seen), "print z");
}

fn expanded_protected(text: &str, table: &Table, seen: &Seen) -> String {
    expanded(text, table, seen).unwrap().1
}

#[test]
fn what_differs_between_paths_or_is_no_plain_command_is_left() {
    let (mut table, seen) = table(
        &[
            ("a", "print A"),
            ("pipe", "ls | cat"),
            ("c", "nocorrect cd"),
        ],
        &[],
        &[],
    );
    let mut other = table.clone();
    other.define(Kind::Regular, "a", Some("print B".into()));
    table.merge(&other);
    let reason = |text, table: &Table| expanded(text, table, &seen).unwrap_err().reason.to_string();
    assert_eq!(reason("a", &table), "not known on every path");
    assert_eq!(
        reason("pipe", &table),
        "value is not one command of plain words"
    );
    assert_eq!(
        reason("c", &table),
        "value is not one command of plain words"
    );
    assert_eq!(expanded_protected("print a", &table, &seen), "print a");
    table.option = None;
    assert_eq!(
        reason("pipe", &table),
        "aliases option not known on every path"
    );
    table.option = Some(false);
    assert_eq!(expanded_protected("pipe", &table, &seen), "\\pipe");
}

#[test]
fn a_name_set_on_one_path_keeps_its_kind() {
    let (mut table, seen) = table(&[], &[], &[]);
    let mut other = table.clone();
    other.define(Kind::Regular, "r", Some("x".into()));
    table.merge(&other);
    assert!(expanded("print r", &table, &seen).is_ok());
    assert!(expanded("r", &table, &seen).is_err());
    table.forget("u");
    assert!(expanded("print u", &table, &seen).is_err());
}
