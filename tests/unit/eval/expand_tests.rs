use std::collections::BTreeMap;

use super::*;
use crate::eval::options::{Opt, Options};
use crate::syntax::known::Known;
use crate::syntax::script;

struct Vars {
    vars: BTreeMap<&'static str, Var>,
    options: Options,
}

impl Env for Vars {
    fn var(&self, name: &str) -> Var {
        self.vars.get(name).cloned().unwrap_or(Var::Unknown)
    }

    fn option(&self, option: Opt) -> Option<bool> {
        self.options.get(option)
    }
}

fn env() -> Vars {
    Vars {
        vars: BTreeMap::from([
            ("HOME", Var::Scalar("/home/me".into())),
            ("IFS", Var::Scalar(" \t\n\0".into())),
            ("ZSH", Var::Scalar("/home/me/.oh-my-zsh".into())),
            ("EMPTY", Var::Scalar(String::new())),
            ("GONE", Var::Unset),
            ("plugins", Var::Array(vec!["git".into(), "fzf".into()])),
            ("file", Var::Scalar("/a/b/name.plugin.zsh".into())),
            ("pattern", Var::Scalar("f*".into())),
            ("spaced", Var::Scalar("a b".into())),
        ]),
        options: Options::default(),
    }
}

fn with(setting: &[&str]) -> Vars {
    let mut env = env();
    let values: Vec<Option<String>> = setting.iter().map(|word| Some((*word).into())).collect();
    env.options.command(Known::Setopt, &values);
    env
}

fn args(text: &str) -> Option<Vec<String>> {
    words(&script::word(text), &env())
}

fn value(text: &str) -> Option<String> {
    scalar(&script::word(text), &env())
}

#[test]
fn quotes_and_parameters_join_into_one_word() {
    assert_eq!(
        args(r#""$ZSH"/lib'/x y'"#),
        Some(vec!["/home/me/.oh-my-zsh/lib/x y".into()])
    );
    assert_eq!(args(r"$'a\tb'"), Some(vec!["a\tb".into()]));
    assert_eq!(args("~/bin"), Some(vec!["/home/me/bin".into()]));
    assert_eq!(args(r"a\ b\\"), Some(vec![r"a b\".into()]));
}

#[test]
fn defaults_and_modifiers_apply() {
    assert_eq!(
        value("${GONE:-/opt/homebrew}/share"),
        Some("/opt/homebrew/share".into())
    );
    assert_eq!(value("${EMPTY-set}"), Some(String::new()));
    assert_eq!(value("${EMPTY:-unset}"), Some("unset".into()));
    assert_eq!(value("${file:t}"), Some("name.plugin.zsh".into()));
    assert_eq!(value("${file:h:t}"), Some("b".into()));
    assert_eq!(value("${file:r}"), Some("/a/b/name.plugin".into()));
}

#[test]
fn modifiers_follow_zsh_on_trailing_slashes_and_dot_files() {
    let cases = [
        ("a/", 'h', "."),
        ("a/", 't', "a"),
        ("/a/b/", 'h', "/a"),
        ("//a", 'h', "//"),
        ("a//b", 'h', "a"),
        ("", 'h', "."),
        (".zshrc", 'r', ""),
        (".zshrc", 'e', "zshrc"),
        ("a/.b", 'r', "a/"),
        ("/a/./b/../c", 'a', "/a/c"),
    ];
    for (input, modifier, expected) in cases {
        assert_eq!(
            modify(input, modifier).as_deref(),
            Some(expected),
            "{input}:{modifier}"
        );
    }
    assert_eq!(modify("a", 'U'), None);
}

#[test]
fn unbraced_modifiers_are_not_evaluated() {
    assert_eq!(value("$file:r"), None);
    assert_eq!(value("$HOME:/usr/bin"), Some("/home/me:/usr/bin".into()));
}

#[test]
fn unknown_values_are_not_evaluated() {
    assert_eq!(args("$NEVER_SET"), None);
    assert_eq!(args("${GONE:-$NEVER_SET}"), None);
    assert_eq!(args("$(date)"), None);
    assert_eq!(args("${(k)plugins}"), None);
    assert_eq!(args("$1"), None);
}

#[test]
fn whole_arrays_expand_to_elements() {
    assert_eq!(args("$plugins"), Some(vec!["git".into(), "fzf".into()]));
    assert_eq!(
        args(r#""${plugins[@]}""#),
        Some(vec!["git".into(), "fzf".into()])
    );
    assert_eq!(value(r#""$plugins""#), Some("git fzf".into()));
    assert_eq!(
        args("x${plugins}y"),
        Some(vec!["xgit".into(), "fzfy".into()])
    );
}

#[test]
fn arrays_join_with_the_first_character_of_ifs() {
    let mut env = env();
    env.vars.insert("IFS", Var::Scalar(":".into()));
    let joined = |text| scalar(&script::word(text), &env);
    assert_eq!(joined(r#""$plugins""#), Some("git:fzf".into()));
}

#[test]
fn unquoted_empty_words_disappear() {
    assert_eq!(args("$GONE"), Some(Vec::new()));
    assert_eq!(args(r#""$GONE""#), Some(vec![String::new()]));
    assert_eq!(args("${GONE:-}"), Some(Vec::new()));
    assert_eq!(args(r#"${GONE:-""}"#), Some(vec![String::new()]));
    assert_eq!(args("{,}"), Some(vec![String::new(), String::new()]));
}

#[test]
fn braces_expand_before_globbing() {
    let root = tempfile::tempdir().unwrap();
    for name in ["01-a.zsh", "02-b.zsh", "10-c.zsh", "x.txt"] {
        std::fs::write(root.path().join(name), "").unwrap();
    }
    let base = root.path().display();
    let found = args(&format!("{base}/{{0[2-9],[1-9][0-9]}}-*.zsh(N)")).unwrap();
    assert_eq!(
        found,
        vec![format!("{base}/02-b.zsh"), format!("{base}/10-c.zsh")]
    );
    assert_eq!(args(&format!("{base}/*.none(N)")), Some(Vec::new()));
    assert_eq!(args(&format!("{base}/*.none")), None);
    assert_eq!(
        args("{1..3}"),
        Some(vec!["1".into(), "2".into(), "3".into()])
    );
}

#[test]
fn braces_end_parameter_names_and_keep_their_alternatives_whole() {
    let env = Vars {
        vars: BTreeMap::from([("x", Var::Scalar("X".into()))]),
        options: Options::default(),
    };
    let expand = |text| words(&script::word(text), &env);
    assert_eq!(expand("$x{a,b}"), Some(vec!["Xa".into(), "Xb".into()]));
    assert_eq!(
        expand(r"{a\,b,'c,d'}"),
        Some(vec!["a,b".into(), "c,d".into()])
    );
    assert_eq!(expand("{01..03}"), None);
    assert_eq!(expand("{a..c}"), None);
}

#[test]
fn a_pattern_that_ends_in_a_slash_matches_directories_and_keeps_the_slash() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().display();
    for name in ["a", "c"] {
        std::fs::create_dir(root.path().join(name)).unwrap();
    }
    std::fs::write(root.path().join("file"), "").unwrap();
    std::os::unix::fs::symlink("a", root.path().join("link")).unwrap();
    std::os::unix::fs::symlink("file", root.path().join("other")).unwrap();
    std::os::unix::fs::symlink("nowhere", root.path().join("dangling")).unwrap();
    assert_eq!(
        args(&format!("{base}/*/")),
        Some(vec![
            format!("{base}/a/"),
            format!("{base}/c/"),
            format!("{base}/link/"),
        ])
    );
    assert_eq!(args(&format!("{base}/none*/(N)")), Some(Vec::new()));
    assert_eq!(args(&format!("{base}/*//")), None);
    std::fs::create_dir(root.path().join("a-b")).unwrap();
    assert_eq!(args(&format!("{base}/*/")), None);
}

#[test]
fn qualifiers_other_than_null_glob_are_not_modelled() {
    assert_eq!(args("/tmp/*(N-/)"), None);
}

#[test]
fn globs_need_an_absolute_pattern_and_an_order_every_locale_agrees_on() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().display();
    std::fs::write(root.path().join("a.zsh"), "").unwrap();
    assert_eq!(args("*.zsh"), None);
    assert_eq!(
        args(&format!("{base}/*.zsh")),
        Some(vec![format!("{base}/a.zsh")])
    );
    std::fs::write(root.path().join("B.zsh"), "").unwrap();
    assert_eq!(args(&format!("{base}/*.zsh")), None);
    assert!(collates("02-utils.zsh", "10-history.zsh"));
    assert!(collates("96-dev-hooks.zsh", "96-git-hooks.zsh"));
    assert!(!collates("a-b.zsh", "a_b.zsh"));
    assert_eq!(
        collates("cli.zsh", "clipboard.zsh"),
        cfg!(target_os = "macos")
    );
    assert_eq!(args("["), Some(vec!["[".into()]));
}

#[test]
fn conditions_join_arrays_and_read_doubled_stars_as_one() {
    assert_eq!(value("$plugins"), Some("git fzf".into()));
    let pattern = pattern(&script::word("**.zsh"), &env()).unwrap();
    assert!(pattern.matches("a/b.zsh"));
}

#[test]
fn parameter_values_are_neither_globbed_nor_patterns() {
    assert_eq!(args("$pattern"), Some(vec!["f*".into()]));
    let pattern = pattern(&script::word("$pattern"), &env()).unwrap();
    assert!(pattern.matches("f*"));
    assert!(!pattern.matches("foo"));
}

#[test]
fn patterns_match_quoted_parts_literally() {
    let pattern = pattern(&script::word(r#"*"$ZSH/*"*"#), &env()).unwrap();
    assert!(pattern.matches("x:/home/me/.oh-my-zsh/*:y"));
    assert!(!pattern.matches("x:/home/me/.oh-my-zsh/lib:y"));
}

#[test]
fn double_quoted_defaults_keep_their_quotes_and_tildes() {
    assert_eq!(value(r#""${GONE:-~}""#), Some("~".into()));
    assert_eq!(value("${GONE:-~/x}"), Some("/home/me/x".into()));
    assert_eq!(value(r#""${GONE:-'a b'}""#), None);
}

#[test]
fn assignments_expand_tildes_after_colons() {
    let assign = |text| assigned(&script::word(text), &env());
    assert_eq!(
        assign("~/a:~/b:x~"),
        Some("/home/me/a:/home/me/b:x~".into())
    );
    assert_eq!(assign("a:=ls"), None);
}

#[test]
fn options_that_change_expansion_are_respected() {
    let expand = |text, env: &Vars| words(&script::word(text), env);
    assert_eq!(expand("$spaced", &env()), Some(vec!["a b".into()]));
    assert_eq!(expand("$spaced", &with(&["shwordsplit"])), None);
    assert_eq!(expand("$pattern", &with(&["globsubst"])), None);
    assert_eq!(expand("$plugins", &with(&["ksharrays"])), None);
    assert_eq!(expand("x$plugins", &with(&["rcexpandparam"])), None);
    assert_eq!(expand("{a,b}", &with(&["ignorebraces"])), None);
    assert_eq!(expand("{ab}", &with(&["braceccl"])), None);
    assert_eq!(expand("x=~/y", &with(&["magicequalsubst"])), None);
    assert_eq!(expand("x#", &env()), Some(vec!["x#".into()]));
    assert_eq!(expand("x#", &with(&["extendedglob"])), None);
    assert_eq!(expand("=ls", &env()), None);
    assert_eq!(expand("/tmp/*", &with(&["globdots"])), None);
    assert_eq!(expand("$GONE", &with(&["nounset"])), None);
}

#[test]
fn filters_drop_the_elements_a_pattern_matches() {
    let expand = |text| words(&script::word(text), &env());
    assert_eq!(expand(r#""${(@)plugins:#g*}""#), Some(vec!["fzf".into()]));
    assert_eq!(expand(r#""${(@)plugins:#fzf}""#), Some(vec!["git".into()]));
    assert_eq!(
        expand(r#""${(@)plugins:#nothing}""#),
        Some(vec!["git".into(), "fzf".into()])
    );
    assert_eq!(expand(r#""${(@)plugins:#$OTHER}""#), None);
}

#[test]
fn index_subscripts_find_the_element_that_is_the_word() {
    let mut env = env();
    let list = ["/usr/bin", "git", "", "a*", "/usr/bin"].map(String::from);
    env.vars.insert("list", Var::Array(list.to_vec()));
    env.vars.insert("dir", Var::Scalar("/usr".into()));
    let index = |text| scalar(&script::word(text), &env);
    for (text, expected) in [
        ("${list[(i)git]}", "2"),
        ("${list[(I)$dir/bin]}", "5"),
        ("${list[(ie)${dir}/bin]}", "1"),
        ("${list[(Ie)$dir/bin]}", "5"),
        ("$list[(eI)git]", "2"),
        ("\"${list[(Ie)$EMPTY]}\"", "3"),
        ("${list[(I)none]}", "0"),
        ("${list[(i)none]}", "6"),
        ("${list[(Ie)$pattern]}", "0"),
        ("x$list[(i)git]:", "x2:"),
    ] {
        assert_eq!(index(text).as_deref(), Some(expected), "{text}");
    }
}

#[test]
fn index_subscripts_zsh_reads_another_way_are_not_evaluated() {
    let mut env = env();
    env.vars.insert("list", Var::Array(vec!["a*".into()]));
    for text in [
        "${list[(I)a*]}",
        "${list[(I)$pattern]}",
        "${list[(Ie)a*]}",
        "${list[(Ie)'git']}",
        "${list[(Ie)a b]}",
        "${list[(Ie)$GONE]}",
        "${list[(Ie)$plugins]}",
        "${list[(Ie)$NEVER_SET]}",
        "${list[(Ie)$file:t]}",
        "${list[(r)git]}",
        "${list[(In:2:)git]}",
        "${list[1]}",
        "${file[(I)a]}",
        "${NEVER_SET[(Ie)a]}",
        "$list[(Ie)git]:h",
        "\"$list[(Ie)\"git\"]\"",
    ] {
        assert_eq!(scalar(&script::word(text), &env), None, "{text}");
    }
    let expand = |text, env: &Vars| scalar(&script::word(text), env);
    assert_eq!(expand("${plugins[(Ie)git]}", &with(&["ksharrays"])), None);
    assert_eq!(
        expand("${plugins[(Ie)$pattern]}", &with(&["globsubst"])),
        None
    );
    assert_eq!(
        expand("${plugins[(Ie)git]}", &with(&["globsubst"])),
        Some("1".into())
    );
}

fn refused(text: &str, setting: &[&str]) -> bool {
    may_refuse(&script::word(text), &with(setting))
}

#[test]
fn a_pattern_or_name_the_build_could_not_expand_may_be_refused() {
    for word in [
        "/nonexistent/dot-zsh/*",
        "$UNKNOWN/*.zsh",
        "*.zsh",
        "--exclude=*.o",
        "file?",
        "/etc/host[s",
        "x[",
        "$UNKNOWN/*(^N)",
        "$UNKNOWN/*(oN)",
        "$UNKNOWN/*(e:N:)",
        "$UNKNOWN/(a|b)",
        "$~UNKNOWN",
        "${~UNKNOWN}",
        "${(s: :)~UNKNOWN}",
        "~no-such-user",
        "~$UNKNOWN",
        "=no-such-command",
    ] {
        assert!(refused(word, &[]), "{word}");
    }
    assert!(refused("$UNKNOWN", &["globsubst"]));
    assert!(refused("$(print x)", &["globsubst"]));
    assert!(refused("x^y", &["extendedglob"]));
    assert!(refused("$UNKNOWN/*(#qN)", &[]));
    assert!(refused("$UNKNOWN/*", &["nullglob", "cshnullglob"]));
    assert!(refused("x[", &["nonomatch"]));
}

#[test]
fn a_word_zsh_takes_as_written_or_empties_is_not_refused() {
    for word in [
        "plain",
        "[",
        "]",
        "'*'",
        "\"$UNKNOWN/*\"",
        r"\*",
        "$'*'",
        "$UNKNOWN",
        "$UNKNOWN/lib",
        "${UNKNOWN[*]}",
        "$UNKNOWN[*]",
        "$terminfo[kcuu1]",
        "$?",
        "$*",
        "$#",
        "$((1 * 2))",
        "$(print '*')",
        "`print '*'`",
        "<(print '*')",
        "=(print '*')",
        "{a,b}",
        "x^y",
        "~/bin",
        "~",
        "$UNKNOWN/*(N)",
        "$UNKNOWN/*(N.)",
        "$UNKNOWN/*(.N)",
        "$UNKNOWN/*(-.DN)",
        "$UNKNOWN/*(N:t)",
        "$UNKNOWN/*(Nom[1])",
        "name=value",
    ] {
        assert!(!refused(word, &[]), "{word}");
    }
    assert!(!refused("$UNKNOWN/*", &["nonomatch"]));
    assert!(!refused("$UNKNOWN/*", &["nullglob"]));
    assert!(!refused("~no-such-user", &["nonomatch"]));
    assert!(!refused("$UNKNOWN/*", &["noglob"]));
    assert!(!refused("=no-such-command", &["noequals"]));
    assert!(!refused("$UNKNOWN/*(#qN)", &["extendedglob"]));
}

#[test]
fn a_pattern_that_begins_a_name_with_a_dot_names_the_files_zsh_names() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().display();
    std::fs::write(root.path().join(".zsh_local"), "").unwrap();
    let local = Some(vec![format!("{base}/.zsh_local")]);
    for pattern in [".zsh_*(N)", ".zsh_*", ".*(N)", ".*", ".?sh_local(N)"] {
        let found = args(&format!("{base}/{pattern}"));
        assert!(found.is_none() || found == local, "{pattern}: {found:?}");
    }
}

#[test]
fn a_globbed_word_keeps_the_slashes_its_pattern_has() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().display();
    std::fs::create_dir(root.path().join("sub")).unwrap();
    std::fs::write(root.path().join("a.zsh"), "").unwrap();
    for (pattern, word) in [
        ("/*/", "/sub/"),
        ("/*/(N)", "/sub/"),
        ("//*.zsh", "//a.zsh"),
    ] {
        let found = args(&format!("{base}{pattern}"));
        let named = Some(vec![format!("{base}{word}")]);
        assert!(found.is_none() || found == named, "{pattern}: {found:?}");
    }
}
