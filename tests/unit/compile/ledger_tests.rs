use super::*;
use crate::syntax::script::parse;

fn touches(name: &str, values: &[&str]) -> Vec<(Touch, Key)> {
    let values: Vec<String> = values.iter().map(ToString::to_string).collect();
    command_touches(name, &values)
}

fn define(kind: Namespace, name: &str) -> (Touch, Key) {
    (Touch::Define, (kind, name.to_string()))
}

fn body(text: &str) -> Names {
    read_body(&parse(text).unwrap().lists, true).names
}

#[test]
fn commands_define_names_in_the_shell_tables() {
    assert_eq!(
        touches("alias", &["-g", "ll=ls -l", "la"]),
        vec![define(Namespace::Alias, "ll")]
    );
    assert_eq!(
        touches("unalias", &["ga", "gc"]),
        vec![
            define(Namespace::Alias, "ga"),
            define(Namespace::Alias, "gc")
        ]
    );
    assert_eq!(
        touches("unset", &["-f", "f"]),
        vec![define(Namespace::Function, "f")]
    );
    assert_eq!(
        touches("setopt", &["NO_AUTO_CD"]),
        vec![define(Namespace::Option, "autocd")]
    );
    assert_eq!(
        touches("zstyle", &[":completion:*", "menu", "select"]),
        vec![define(Namespace::Zstyle, ":completion:* menu")]
    );
    assert_eq!(
        touches("zstyle", &["-s", ":x", "style", "var"]),
        vec![
            (Touch::Call, (Namespace::Zstyle, ":x style".to_string())),
            define(Namespace::Var, "var")
        ]
    );
    assert_eq!(
        touches("zle", &["-N", "widget", "fn"]),
        vec![define(Namespace::Widget, "widget")]
    );
    assert_eq!(
        touches("compdef", &["_git", "gg", "ggpnp=git-checkout"]),
        vec![
            define(Namespace::Completion, "gg"),
            define(Namespace::Completion, "ggpnp")
        ]
    );
    assert_eq!(
        touches("compdef", &["-d", "x"]),
        vec![define(Namespace::Completion, "x")]
    );
    assert_eq!(
        touches("add-zsh-hook", &["chpwd", "hook"]),
        vec![define(Namespace::Var, "chpwd_functions")]
    );
    assert_eq!(
        touches("git_main_branch", &[]),
        vec![(
            Touch::Call,
            (Namespace::Function, "git_main_branch".to_string())
        )]
    );
}

#[test]
fn names_known_only_at_runtime_stand_for_any_name() {
    assert_eq!(
        touches("alias", &["\"$1\"=eza -l"]),
        vec![define(Namespace::Alias, "*")]
    );
    assert_eq!(
        touches("unfunction", &["$fn"]),
        vec![define(Namespace::Function, "*")]
    );
    assert!(touches("$cmd", &["x"]).is_empty());
}

#[test]
fn bodies_skip_their_locals_and_local_options() {
    let names = body(
        "local count\ncount=1\nshared=1\nsetopt localoptions extendedglob\nalias \"$1\"=x\nhelper\nIFS= read -r line",
    );
    assert!(names.defined.contains(&(Namespace::Var, "shared".into())));
    assert!(!names.defined.contains(&(Namespace::Var, "count".into())));
    assert!(!names.defined.contains(&(Namespace::Var, "IFS".into())));
    assert!(!names.defined.iter().any(|key| key.0 == Namespace::Option));
    assert!(names.defined.contains(&(Namespace::Alias, "*".into())));
    assert!(
        names
            .called
            .contains(&(Namespace::Function, "helper".into()))
    );
}

#[test]
fn later_definitions_and_calls_conflict_with_what_deferred_code_defines() {
    let mut names = Names::default();
    names.defined.insert((Namespace::Alias, "ll".into()));
    names.defined.insert((Namespace::Function, "helper".into()));
    names.called.insert((Namespace::Function, "compdef".into()));
    let key = |kind: Namespace, name: &str| (kind, name.to_string());
    assert!(
        names
            .conflict(Touch::Define, &key(Namespace::Alias, "ll"))
            .is_some()
    );
    assert!(
        names
            .conflict(Touch::Call, &key(Namespace::Function, "helper"))
            .is_some()
    );
    assert!(
        names
            .conflict(Touch::Call, &key(Namespace::Function, "compdef"))
            .is_none()
    );
    assert!(
        names
            .conflict(Touch::Define, &key(Namespace::Function, "compdef"))
            .is_some()
    );
    assert!(
        names
            .conflict(Touch::Define, &key(Namespace::Alias, "la"))
            .is_none()
    );
    names.defined.insert((Namespace::Alias, "*".into()));
    assert_eq!(
        names
            .conflict(Touch::Define, &key(Namespace::Alias, "la"))
            .as_deref(),
        Some("alias names set at runtime, alias la changed later")
    );
}

#[test]
fn rolling_back_drops_what_dead_code_recorded() {
    let mut ledger = Ledger::default();
    ledger.event(Touch::Define, (Namespace::Alias, "kept".into()));
    let mark = ledger.mark();
    ledger.event(Touch::Define, (Namespace::Alias, "dead".into()));
    ledger.compinit = Some(0);
    ledger.reset(mark);
    assert_eq!(
        ledger.events,
        vec![(Touch::Define, (Namespace::Alias, "kept".into()))]
    );
    assert_eq!(ledger.compinit, None);
}

#[test]
fn compdef_after_a_deferred_compinit_is_queued_behind_it() {
    let mut ledger = Ledger {
        compinit: Some(0),
        ..Ledger::default()
    };
    ledger.event(Touch::Define, (Namespace::Completion, "gg".into()));
    ledger.event(Touch::Define, (Namespace::Alias, "gg".into()));
    assert_eq!(ledger.events[0].0, Touch::Queued(0));
    assert_eq!(ledger.events[1].0, Touch::Define);
}

#[test]
fn builtin_runs_the_command_it_names() {
    assert_eq!(
        touches("builtin", &["setopt", "no_aliases"]),
        vec![define(Namespace::Option, "aliases")]
    );
    assert_eq!(
        touches("noglob", &["-", "alias", "ll=ls -l"]),
        vec![define(Namespace::Alias, "ll")]
    );
    assert_eq!(
        touches("command", &["alias", "ll=ls -l"]),
        vec![(Touch::Call, (Namespace::Function, "command".into()))]
    );
}

#[test]
fn bodies_read_commands_behind_precommand_modifiers() {
    let names = body("builtin local own\nown=1\nnoglob typeset scoped=1\nnocorrect alias ll=x");
    assert!(!names.defined.contains(&(Namespace::Var, "own".into())));
    assert!(!names.defined.contains(&(Namespace::Var, "scoped".into())));
    assert!(names.defined.contains(&(Namespace::Alias, "ll".into())));
}

#[test]
fn only_local_options_keep_option_changes_in_the_body() {
    let options = |text: &str| {
        body(text)
            .defined
            .into_iter()
            .filter(|key| key.0 == Namespace::Option)
            .count()
    };
    assert_eq!(options("emulate -L zsh -o no_multibyte\nsetopt autocd"), 0);
    assert_eq!(options("builtin 'setopt' local_options autocd"), 0);
    assert_eq!(options("setopt localtraps autocd"), 2);
    assert_eq!(options("emulate -- -L zsh\nsetopt autocd"), 1);
    assert_eq!(
        options("[[ -n $x ]] && setopt localoptions\nsetopt autocd"),
        2
    );
}

#[test]
fn a_subscripted_assignment_to_a_local_stays_local() {
    let names = body("local -A m\nlocal m[k]=2\nm[k]=3\ng[k]=1");
    assert!(!names.defined.contains(&(Namespace::Var, "m".into())));
    assert!(names.defined.contains(&(Namespace::Var, "g".into())));
}

#[test]
fn bindkey_in_a_substitution_reads_the_binding() {
    let names = body("binding=$(builtin bindkey '^I')\nbindkey '^T' widget\n");
    assert!(
        names
            .called
            .contains(&(Namespace::Bindkey, "main ^I".to_string()))
    );
    assert!(
        names
            .defined
            .contains(&(Namespace::Bindkey, "main ^T".to_string()))
    );
}

#[test]
fn a_runtime_key_binding_conflicts_with_any_key_of_its_keymap() {
    let names = body("bindkey -M vicmd \"$1\" widget\n");
    let later = |name: &str| (Namespace::Bindkey, name.to_string());
    assert!(names.conflict(Touch::Define, &later("vicmd ^R")).is_some());
    assert!(names.conflict(Touch::Define, &later("main ^R")).is_none());
}

#[test]
fn what_a_callee_sets_in_its_callers_locals_stays_local() {
    let mut ledger = Ledger::default();
    for (name, text) in [
        ("helper", "REPLY=1\nalias h=x"),
        ("scoped", "local REPLY\nhelper"),
        ("both", "scoped\nhelper"),
    ] {
        let body = read_body(&parse(text).unwrap().lists, true);
        ledger.bodies.insert(name.to_string(), body);
    }
    let run = |text: &str| {
        ledger
            .running(&read_body(&parse(text).unwrap().lists, true))
            .0
    };
    let reply = define(Namespace::Var, "REPLY");
    assert!(!run("scoped").contains(&reply));
    assert!(run("scoped").contains(&define(Namespace::Alias, "h")));
    assert!(run("both").contains(&reply));
    assert!(!run("() { local REPLY; helper }").contains(&reply));
    assert!(run("() { local REPLY }\nhelper").contains(&reply));
}

#[test]
fn declarations_set_what_they_assign_unless_it_is_local() {
    let names = body(
        "typeset -g kept=1\nexport EXPORTED=1\nlocal own=1\ntypeset scoped=1\nexport \"$1=$2\"",
    );
    assert!(names.defined.contains(&(Namespace::Var, "kept".into())));
    assert!(names.defined.contains(&(Namespace::Var, "EXPORTED".into())));
    assert!(names.defined.contains(&(Namespace::Var, "*".into())));
    assert!(!names.defined.contains(&(Namespace::Var, "own".into())));
    assert!(!names.defined.contains(&(Namespace::Var, "scoped".into())));
    let top = read_body(
        &parse("typeset scoped=1\nlocal own\nown=1\nsetopt localoptions autocd")
            .unwrap()
            .lists,
        false,
    );
    assert!(
        top.names
            .defined
            .contains(&(Namespace::Var, "scoped".into()))
    );
    assert!(top.names.defined.contains(&(Namespace::Var, "own".into())));
    assert!(
        top.names
            .defined
            .contains(&(Namespace::Option, "autocd".into()))
    );
}

#[test]
fn assignments_to_table_entries_define_what_they_name() {
    let names = body(
        "functions[f]='print x'\naliases[ll]='ls -l'\ngaliases[G]='| grep'\nsaliases[pdf]=open\n_comps[gh]=_gh\nmap[key]=1\nfpath[1,0]=(/x)\ntypeset -g 'cache[k]=v'",
    );
    for key in [
        (Namespace::Function, "f"),
        (Namespace::Alias, "ll"),
        (Namespace::Alias, "G"),
        (Namespace::Alias, "pdf"),
        (Namespace::Completion, "gh"),
        (Namespace::Var, "map"),
        (Namespace::Var, "fpath"),
        (Namespace::Var, "cache"),
    ] {
        assert!(names.defined.contains(&(key.0, key.1.into())), "{key:?}");
    }
    assert!(names.called.contains(&(Namespace::Var, COMPS.into())));
    let runtime = body("aliases[$name]=x\n_comps=()");
    assert!(runtime.defined.contains(&(Namespace::Alias, "*".into())));
    assert!(
        runtime
            .defined
            .contains(&(Namespace::Completion, "*".into()))
    );
    assert_eq!(
        touches("unset", &["functions[f]", "map[key]"]),
        vec![
            define(Namespace::Function, "f"),
            define(Namespace::Var, "map")
        ]
    );
}

#[test]
fn builtins_that_assign_define_their_targets() {
    let vars = |name: &str, values: &[&str]| -> Vec<String> {
        touches(name, values)
            .into_iter()
            .map(|(_, (kind, name))| format!("{kind} {name}"))
            .collect()
    };
    assert_eq!(
        vars("read", &["-r", "-d", ":", "-t", "5", "line", "rest"]),
        ["var line", "var rest"]
    );
    assert_eq!(vars("read", &["-rA"]), ["var reply"]);
    assert_eq!(vars("read", &["-k1"]), ["var REPLY"]);
    assert_eq!(vars("read", &["answer?Continue? "]), ["var answer"]);
    assert_eq!(vars("print", &["-f", "%s", "-v", "out", "x"]), ["var out"]);
    assert_eq!(vars("printf", &["-v", "out", "%s", "x"]), ["var out"]);
    assert_eq!(
        vars("getopts", &["ab:", "opt"]),
        ["var opt", "var OPTARG", "var OPTIND"]
    );
    assert_eq!(
        vars(
            "zparseopts",
            &[
                "-D",
                "-a",
                "flags",
                "-Aopts",
                "h=help",
                "v+:=verbose",
                "q",
                "$spec"
            ]
        ),
        ["var flags", "var opts", "var help", "var verbose", "var *"]
    );
    assert_eq!(vars("let", &["x = 1", "y++", "z == 2"]), ["var x", "var y"]);
}

#[test]
fn arithmetic_assignments_name_their_parameters() {
    assert_eq!(
        arithmetic_assigned(
            "x = 1, y += 2, z == 3, w <= 4, ++a, b--, c[i] = 5, $name = 6, 16#ff, s <<= 1"
        ),
        ["x", "y", "a", "b", "c[i]", "*", "s"]
    );
}

#[test]
fn loops_and_expansions_assign_their_parameters() {
    let names = body(
        "for k v in a b; do :; done\nfor old new (\n  a b\n); do :; done\nfor ((i = 0; i < 3; i++)); do :; done\n(( total += 1 ))\n: ${cache:=x} ${keep:-w}\nprint $(( n++ ))\nx=$(: ${sub:=1})",
    );
    for name in ["k", "v", "old", "new", "i", "total", "cache", "n"] {
        assert!(
            names.defined.contains(&(Namespace::Var, name.into())),
            "{name}"
        );
    }
    for name in ["keep", "sub", "a", "b", "*"] {
        assert!(
            !names.defined.contains(&(Namespace::Var, name.into())),
            "{name}"
        );
    }
}

#[test]
fn functions_a_called_function_defines_are_known_to_later_calls() {
    let mut ledger = Ledger::default();
    let outer = read_body(&parse("inner() { REPLY=1 }\ninner").unwrap().lists, true);
    ledger.bodies.insert("outer".to_string(), outer);
    let call = read_body(&parse("outer").unwrap().lists, true);
    let (touches, functions) = ledger.running(&call);
    assert!(touches.contains(&define(Namespace::Var, "REPLY")));
    assert!(functions.contains_key("inner"));
}

#[test]
fn zstyle_lookups_read_the_style_and_set_their_variable() {
    let read = |name: &str| (Touch::Call, (Namespace::Zstyle, name.to_string()));
    assert_eq!(
        touches("zstyle", &["-a", ":omz:plugins:nvm", "lazy-cmd", "cmds"]),
        vec![
            read(":omz:plugins:nvm lazy-cmd"),
            define(Namespace::Var, "cmds")
        ]
    );
    for option in ["-t", "-T", "-m"] {
        assert_eq!(
            touches("zstyle", &[option, ":omz:update", "mode", "x"]),
            vec![read(":omz:update mode")]
        );
    }
    assert_eq!(
        touches("zstyle", &["-g", "styles", ":completion:*"]),
        vec![define(Namespace::Var, "styles"), read("*")]
    );
    assert_eq!(
        touches(
            "zstyle",
            &["-s", ":completion:$curcontext:", "cache-path", "dir"]
        ),
        vec![read("*"), define(Namespace::Var, "dir")]
    );
    assert_eq!(
        touches("zstyle", &["-d", ":x", "a", "b"]),
        vec![
            define(Namespace::Zstyle, ":x a"),
            define(Namespace::Zstyle, ":x b")
        ]
    );
    assert_eq!(
        touches("zstyle", &["-d"]),
        vec![define(Namespace::Zstyle, "*")]
    );
}

#[test]
fn a_zstyle_read_depends_on_each_define_whose_pattern_matches_its_context() {
    let key = |name: &str| (Namespace::Zstyle, name.to_string());
    let mut defines = Names::default();
    defines.defined.insert(key(":completion:* menu"));
    defines.defined.insert(key(":x:^y list"));
    assert!(
        defines
            .conflict(Touch::Call, &key(":completion:complete:git menu"))
            .is_some()
    );
    assert!(
        defines
            .conflict(Touch::Call, &key(":completion:complete:git other"))
            .is_none()
    );
    assert!(
        defines
            .conflict(Touch::Call, &key(":omz:update menu"))
            .is_none()
    );
    assert!(
        defines
            .conflict(Touch::Define, &key(":completion:complete:* menu"))
            .is_none()
    );
    assert!(defines.conflict(Touch::Call, &key(":x:z list")).is_some());
    let mut reads = Names::default();
    reads
        .called
        .insert(key(":omz:plugins:docker legacy-completion"));
    assert!(
        reads
            .conflict(Touch::Define, &key(":omz:plugins:* legacy-completion"))
            .is_some()
    );
    assert!(
        reads
            .conflict(Touch::Define, &key(":omz:* other"))
            .is_none()
    );
    assert!(
        reads
            .conflict(Touch::Call, &key(":omz:plugins:docker legacy-completion"))
            .is_none()
    );
}

#[test]
fn rolling_back_restores_the_function_bodies_dead_code_changed() {
    let mut ledger = Ledger::default();
    let body = |text: &str| read_body(&parse(text).unwrap().lists, true);
    ledger.set_body("kept", Some(body("alias k=x")));
    let mark = ledger.mark();
    ledger.set_body("kept", None);
    ledger.set_body("dead", Some(body("alias d=x")));
    ledger.reset(mark);
    assert!(ledger.bodies.contains_key("kept"));
    assert!(!ledger.bodies.contains_key("dead"));
}
