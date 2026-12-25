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
        vec![
            (Touch::Call, (Namespace::Var, "aliases[la]".into())),
            define(Namespace::Alias, "ll")
        ]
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
        vec![
            (Touch::Call, (Namespace::Var, "chpwd_functions".to_string())),
            define(Namespace::Var, "chpwd_functions"),
            (
                Touch::Call,
                (Namespace::Function, "add-zsh-hook".to_string())
            ),
        ]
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
    assert_eq!(touches("$cmd", &["x"]), unknown());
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
            .map(|reason| reason.to_string())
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
        vec![
            (Touch::Call, (Namespace::Var, "path".into())),
            (Touch::Call, (Namespace::Exported, ANY.into()))
        ]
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
    assert_eq!(options("emulate -- -L zsh\nsetopt autocd"), 2);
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
            .running(
                &read_body(&parse(text).unwrap().lists, true),
                Scope::Here,
                &|_, _| false,
            )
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
    assert!(names.called.contains(&(Namespace::Var, NAMED.into())));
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
    assert_eq!(
        vars("printf", &["-v", "out", "%d", "count"]),
        ["var out", "var count"]
    );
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
}

#[test]
fn arithmetic_assignments_name_their_parameters() {
    let names = body(
        "(( x = 1, y += 2, z == 3, w <= 4, ++a, b--, c[i] = 5, 16#ff, s <<= 1 ))\nlet 'p = 1' q++ 'r == 2'\nprint $[++n] $(( $words[(I)--opt] ))",
    );
    for name in ["x", "y", "a", "b", "c", "s", "p", "q", "n"] {
        assert!(
            names.defined.contains(&(Namespace::Var, name.into())),
            "{name}"
        );
    }
    for name in ["z", "w", "r", "opt", "*"] {
        assert!(
            !names.defined.contains(&(Namespace::Var, name.into())),
            "{name}"
        );
    }
}

#[test]
fn arithmetic_the_parser_cannot_type_still_names_its_parameters() {
    let names = body("(( started = int(rint(EPOCHREALTIME * 1000)) ))");
    assert!(names.defined.contains(&(Namespace::Var, "started".into())));
    let names = body("(( $name = 6 ))");
    assert!(names.defined.contains(&(Namespace::Var, ANY.into())));
}

#[test]
fn defaults_assign_what_zsh_assigns() {
    let names = body(": ${cache::=1} ${1:=x}");
    for name in ["cache", "1"] {
        assert!(
            names.defined.contains(&(Namespace::Var, name.into())),
            "{name}"
        );
    }
    let names = body(": ${(P)target:=x}");
    assert!(names.defined.contains(&(Namespace::Var, ANY.into())));
    assert!(!names.defined.contains(&(Namespace::Var, "target".into())));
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
    let (touches, functions) = ledger.running(&call, Scope::Here, &|_, _| false);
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

#[test]
fn assignments_declarations_and_loops_define_their_names() {
    let names = read_body(
        &parse("a=1 b+=(x)\nexport C=1 -x\nfor d in x; do typeset -g e; done")
            .unwrap()
            .lists,
        false,
    )
    .names;
    for name in ["a", "b", "C", "d", "e"] {
        assert!(names.defines_var(name), "{name}");
    }
    assert!(assigns(
        &parse("noglob read -r line").unwrap().lists,
        "line"
    ));
}

#[test]
fn builtins_of_zsh_and_its_modules_define_what_they_assign() {
    let vars = |text: &str| -> Vec<String> {
        body(text)
            .defined
            .into_iter()
            .filter(|(kind, _)| *kind == Namespace::Var)
            .map(|(_, name)| name)
            .collect()
    };
    assert_eq!(vars("vared line"), ["line"]);
    assert_eq!(vars("shift 2 queue"), ["queue"]);
    assert_eq!(vars("zformat -f out '%a' a:1"), ["out"]);
    assert_eq!(vars("strftime -s stamp %Y 0"), ["stamp"]);
    assert_eq!(vars("sysread -c count chunk"), ["chunk", "count"]);
    assert_eq!(vars("zselect -r 0"), ["reply"]);
    assert_eq!(vars("zstat -A info /"), ["info"]);
    assert_eq!(vars("set -A list a b"), ["list"]);
    assert_eq!(vars("exec {fd}>/dev/null"), ["fd"]);
    assert_eq!(vars("print -r -- x"), Vec::<String>::new());
    assert_eq!(vars("cd -q /"), ["OLDPWD", "PWD", "dirstack"]);
}

#[test]
fn expansions_define_what_they_assign() {
    let vars = |text: &str| -> Vec<String> {
        body(text)
            .defined
            .into_iter()
            .filter(|(kind, _)| *kind == Namespace::Var)
            .map(|(_, name)| name)
            .collect()
    };
    for (text, name) in [
        (": ${dir::=/tmp}", "dir"),
        (": $[n++]", "n"),
        (": ${list[i++]}", "i"),
        ("[[ $x =~ a(b) ]]", "MATCH"),
        ("[[ $x == (#b)a(b) ]]", "match"),
        ("case $x in (#m)a*) ;; esac", "MATCH"),
        (": ${(P)name::=1}", ANY),
        ("print *(e:'reply=(x)':)", ANY),
        (": ${(e)template}", ANY),
    ] {
        assert!(vars(text).contains(&name.to_string()), "{text}");
    }
    assert!(!vars("print *(N.)").contains(&ANY.to_string()));
}

#[test]
fn code_read_at_build_time_defines_what_it_runs() {
    let names = body("eval 'evaled=1'\nsource /dev/null\ntrap 'trapped=1' EXIT");
    assert!(names.defines_var("evaled"));
    assert!(names.defines_var("trapped"));
    assert!(!names.defines_var(ANY));
    for unknown_code in [
        "eval \"$code\"",
        "source $file",
        "trap \"$code\" DEBUG",
        "$cmd",
    ] {
        assert!(body(unknown_code).defines_var(ANY), "{unknown_code}");
    }
    let top = read_body(&parse("trap 'later=1' EXIT").unwrap().lists, false).names;
    assert!(!top.defines_var("later"));
    let signal = read_body(&parse("trap 'seen=$late' USR1").unwrap().lists, false).names;
    assert!(signal.defines_var("seen"));
}

#[test]
fn a_call_to_a_function_the_build_has_not_read_may_change_anything() {
    let ledger = Ledger::default();
    let call = read_body(&parse("helper").unwrap().lists, true);
    let opaque = |name: &str, _: bool| name == "helper";
    let (touches, _) = ledger.running(&call, Scope::Here, &opaque);
    assert!(touches.contains(&define(Namespace::Var, ANY)));
    let (touches, _) = ledger.running(&call, Scope::Here, &|_, _| false);
    assert!(!touches.contains(&define(Namespace::Var, ANY)));
}

#[test]
fn code_that_may_change_anything_conflicts_with_every_name() {
    let mut names = Names::default();
    names.defined.insert((Namespace::Alias, "ll".into()));
    names.defined.insert((Namespace::Var, "x".into()));
    for (touch, key) in unknown() {
        let expected = matches!(key.0, Namespace::Alias | Namespace::Var);
        assert_eq!(names.conflict(touch, &key).is_some(), expected, "{key:?}");
    }
}

#[test]
fn a_name_meets_the_keys_a_walk_of_all_of_them_finds() {
    let kinds = [Namespace::Var, Namespace::Function, Namespace::Alias];
    let names = [
        "a", "ab", "b_c", "!x", "$y", "+z", "*", "\u{2}a*", "\u{2}*c", "zz",
    ];
    let keys: Vec<Key> = kinds
        .iter()
        .flat_map(|kind| names.iter().map(|name| (*kind, (*name).to_string())))
        .collect();
    for seed in 0..600usize {
        let picked = |salt: usize| {
            let pick = move |(at, _): &(usize, &Key)| (seed * 7 + at * 13 + salt).is_multiple_of(5);
            keys.iter()
                .enumerate()
                .filter(pick)
                .map(|(_, key)| key.clone())
        };
        let own = Names {
            defined: picked(1).collect(),
            called: picked(3).collect(),
        };
        for key in &keys {
            for touch in [Touch::Define, Touch::Call] {
                let meets = |set: &BTreeSet<Key>| {
                    set.iter()
                        .any(|own| own.0 == key.0 && covers(key.0, &own.1, &key.1))
                };
                let walked = meets(&own.defined) || (touch != Touch::Call && meets(&own.called));
                assert_eq!(own.conflict(touch, key).is_some(), walked, "{seed} {key:?}");
            }
        }
    }
}
