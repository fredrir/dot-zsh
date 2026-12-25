use super::*;

fn lists(command: &str) -> bool {
    words(command).is_some_and(|words| lists_only(&words))
}

#[test]
fn a_command_that_only_prints_what_the_shell_holds_is_a_listing() {
    for command in [
        "alias",
        "alias -L",
        "builtin alias -Lm '[^+]*'",
        "alias -g",
        "alias -- name",
        "alias -m 'a=*'",
        "bindkey",
        "bindkey '^I'",
        "builtin bindkey '^I'",
        "bindkey -M main '^I'",
        "bindkey -a '^I'",
        "bindkey -L",
        "bindkey -lL main",
        "bindkey -l",
        "bindkey -p '^X'",
        "zle -l",
        "zle -la",
        "builtin zle -lL widget",
    ] {
        assert!(lists(command), "{command}");
    }
}

#[test]
fn a_command_that_may_change_the_shell_or_reads_otherwise_is_not_a_listing() {
    for command in [
        "alias name=value",
        "alias -L 'name=value'",
        "alias +g",
        "alias -x",
        "unalias name",
        "bindkey '^I' widget",
        "bindkey -e",
        "bindkey -e '^I'",
        "bindkey -v",
        "bindkey -s '^I'",
        "bindkey -r '^I'",
        "bindkey -d",
        "bindkey -m",
        "bindkey -N map",
        "bindkey -A emacs main",
        "bindkey -p",
        "bindkey -M main -a '^I'",
        "bindkey -l -M main",
        "bindkey -M",
        "bindkey - '^I' widget",
        "zle",
        "zle -N widget",
        "zle -la -N",
        "zle widget",
        "command alias",
        "setopt",
        "typeset -p name",
        "print -r -- text",
    ] {
        assert!(!lists(command), "{command}");
    }
}

#[test]
fn a_command_zsh_may_read_as_other_words_is_not_taken() {
    for command in [
        "alias $name",
        "bindkey \"^I\"",
        "bindkey ^I",
        "bindkey '^[[A'",
        "bindkey '\\e[A'",
        "alias -m '*' ",
        "alias  -L",
        "bindkey ' '",
        "bindkey ''",
        "alias -m 'a(b)'",
        "alias | cat",
        "alias; alias",
        "alias 2>/dev/null",
        "alias ~",
        "alias {a,b}",
        "alias a*",
    ] {
        assert!(words(command).is_none(), "{command}");
    }
}
