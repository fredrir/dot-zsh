use super::*;

fn form(expansion: &str, after: &str) -> Option<(String, &'static str)> {
    let read = Read::parse(expansion, after)?;
    let form = match read.form {
        Form::Count => "count",
        Form::Whole => "whole",
        Form::Tested => "tested",
        Form::Modified => "modified",
    };
    Some((read.name.to_string(), form))
}

#[test]
fn a_read_of_one_literal_name_is_recognized_by_its_form() {
    let read = |name: &str, form: &'static str| Some((name.to_string(), form));
    assert_eq!(form("$commands[git]", " x"), read("git", "whole"));
    assert_eq!(form("${commands[g++]}", ""), read("g++", "whole"));
    assert_eq!(form("$+commands[fd]", ""), read("fd", "count"));
    assert_eq!(
        form("${+commands[docker-compose]}", ""),
        read("docker-compose", "count")
    );
    assert_eq!(form("${commands[git]:A}", ""), read("git", "modified"));
    assert_eq!(form("${commands[git]:A:h:t}", ""), read("git", "modified"));
    assert_eq!(form("${commands[git]:-$1}", ""), read("git", "tested"));
    assert_eq!(
        form("${commands[git]:+${commands[git]:A}}", ""),
        read("git", "tested")
    );
}

#[test]
fn other_reads_of_the_table_are_left_as_written() {
    for (expansion, after) in [
        ("$commands[git]", ":A"),
        ("$commands[git]", "[1]"),
        ("${commands[$1]}", ""),
        ("${commands[a/b]}", ""),
        ("${commands[(I)g*]}", ""),
        ("${commands[git]-none}", ""),
        ("${commands[git]+some}", ""),
        ("${commands[git]:=x}", ""),
        ("${commands[git]:s/a/b/}", ""),
        ("${commands[git]:1}", ""),
        ("${commands[git]#/usr}", ""),
        ("${commands[git][1]}", ""),
        ("${(q)commands[git]}", ""),
        ("${#commands[git]}", ""),
        ("${+commands[git]:-x}", ""),
        ("${commands[@]}", ""),
        ("${commands[]}", ""),
    ] {
        assert_eq!(form(expansion, after), None, "{expansion}{after}");
    }
}
