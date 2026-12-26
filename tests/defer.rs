#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use pty_process::blocking::Pty;

mod support;

use support::{Bin, Ran, UTILS, environment, executable, pty, tree_pairs};

const OMZ: &str = r#"autoload -U compaudit compinit zrecompile
if [[ -z "$ZSH_COMPDUMP" ]]; then
  ZSH_COMPDUMP="$HOME/.zcompdump"
fi
mark compinit
[[ -n $SLOW_COMPINIT ]] && sleep $SLOW_COMPINIT
compinit -u -d "$ZSH_COMPDUMP"
_omz_source() {
  local context filepath="$1"
  case "$filepath" in
  lib/*) context="lib:${filepath:t:r}" ;;
  plugins/*) context="plugins:${filepath:h:t}" ;;
  esac
  local disable_aliases=0
  zstyle -T ":omz:${context}" aliases || disable_aliases=1
  local -A aliases_pre galiases_pre
  if (( disable_aliases )); then
    aliases_pre=("${(@kv)aliases}")
    galiases_pre=("${(@kv)galiases}")
  fi
  if [[ -f "$ZSH_CUSTOM/$filepath" ]]; then
    source "$ZSH_CUSTOM/$filepath"
  elif [[ -f "$ZSH/$filepath" ]]; then
    source "$ZSH/$filepath"
  fi
  if (( disable_aliases )); then
    if (( #aliases_pre )); then
      aliases=("${(@kv)aliases_pre}")
    else
      (( #aliases )) && unalias "${(@k)aliases}"
    fi
    if (( #galiases_pre )); then
      galiases=("${(@kv)galiases_pre}")
    else
      (( #galiases )) && unalias "${(@k)galiases}"
    fi
  fi
}
for plugin ($plugins); do
  _omz_source "plugins/$plugin/$plugin.plugin.zsh"
done
unset plugin
"#;

const RC: &str = r#"# dot-zsh: omit
if [[ -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.zsh ]]; then
  source $HOME/.cache/build/zshrc.zsh
  return
fi
source "$CONF/utils.zsh"
mark() { print -r -- $1 >> $HOME/order.log }
plugins=(alpha beta)
source "$ZSH/oh-my-zsh.sh"
mark main
cached_eval tool-completion tool --completions zsh
source "$CONF/late.zsh"
source "$CONF/locals.zsh"
source "$CONF/after.zsh"
autoload -Uz add-zle-hook-widget
_line_init_mark() { print -r -- ok >| $HOME/line-init; add-zle-hook-widget -d line-init _line_init_mark }
add-zle-hook-widget line-init _line_init_mark
[[ -n $SLOW_START ]] && sleep $SLOW_START
_first() { mark prompt; precmd_functions=(${precmd_functions:#_first}) }
precmd_functions+=(_first)
PROMPT='READY> '
"#;

const REPORT: &str = r#"print -r -- "order=${(j: :)${(f)"$(<$HOME/order.log)"}} alias=$+aliases[al] fns=$+functions[alpha_fn]$+functions[tool_fn]$+functions[late_fn] hidden=${hidden-unset} locals=${locals_var-unset} comp=$_comps[shared-cmd] left=${(k)functions[(I)__dz_*]}${+__dz_fpath}" >| $HOME/report"#;

const TOOL: &str = "#!/bin/sh\nprintf 'mark tool\\ntool_fn() { print tool }\\n'\n";

fn fixture() -> tempfile::TempDir {
    let root = tree_pairs(&[
        (
            "config.toml",
            "output = \".cache/build\"\nambient = [\"HOME\", \"ZSH_CUSTOM\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\nenv = [\"zsh/env.zsh\"]\n\n[defer]\ncompinit = true\nplugins = [\"alpha\"]\nevals = [\"tool-*\"]\nfiles = [\"zsh/late.zsh\", \"zsh/locals.zsh\"]\n\n[fold]\ncommands = []\n",
        ),
        (
            "zsh/env.zsh",
            "export CONF=\"$HOME/zsh\"\nexport ZSH=\"$HOME/omz\"\nexport XDG_CACHE_HOME=\"$HOME/.cache\"\n",
        ),
        ("zsh/rc.zsh", RC),
        ("zsh/utils.zsh", UTILS),
        ("zsh/late.zsh", "mark late\nlate_fn() { print late }\n"),
        ("zsh/locals.zsh", "typeset locals_var=kept\nmark locals\n"),
        (
            "zsh/after.zsh",
            "mark after\n_after() { : }\ncompdef _after shared-cmd\ndefer 'mark queued'\n",
        ),
        ("omz/oh-my-zsh.sh", OMZ),
        (
            "omz/plugins/alpha/alpha.plugin.zsh",
            "mark alpha\nlocal hidden=1\nalias al='print alpha'\nalpha_fn() { print alpha }\n_alpha() { : }\ncompdef _alpha shared-cmd\n_alpha_widget() { BUFFER='mark widget' }\nzle -N alpha-widget _alpha_widget\nbindkey '^Xa' alpha-widget\n",
        ),
        ("omz/plugins/beta/beta.plugin.zsh", "mark beta\n"),
        (".zshenv", "source $HOME/zsh/env.zsh\n"),
        (
            ".zshrc",
            "HISTFILE=$HOME/.history\nsource $HOME/zsh/rc.zsh\nHISTFILE=$HOME/.history\n",
        ),
    ]);
    fs::create_dir_all(root.path().join("bin")).unwrap();
    executable(&root.path().join("bin/tool"), TOOL);
    root
}

fn append(path: &Path, text: &str) {
    let text = fs::read_to_string(path).unwrap() + text;
    fs::write(path, text).unwrap();
}

fn path(root: &Path) -> String {
    format!("{}:/usr/bin:/bin", root.join("bin").display())
}

fn build(root: &Path) -> Ran {
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .home(root)
        .env("PATH", path(root))
        .env_remove("ZSH_CUSTOM")
        .run()
}

struct Shell {
    child: Child,
    master: Pty,
    output: Vec<u8>,
}

impl Shell {
    fn spawn(root: &Path, args: &[&str], extra: &[(&str, &str)]) -> Shell {
        let (master, slave) = pty::open_pty(24, 160);
        let child = pty_process::blocking::Command::new("zsh")
            .args(args)
            .current_dir(root)
            .env_clear()
            .envs(environment(root))
            .env("HISTFILE", root.join(".history"))
            .env("PATH", path(root))
            .env("TERM", "xterm")
            .envs(extra.iter().copied())
            .spawn(slave)
            .unwrap();
        Shell {
            child,
            master,
            output: Vec::new(),
        }
    }

    fn wait_until(&mut self, done: impl Fn(&[u8]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(&self.output) {
            assert!(
                Instant::now() < deadline,
                "timed out: {}",
                String::from_utf8_lossy(&self.output)
            );
            pty::read_available(&self.master, &mut self.output, 20);
        }
    }

    fn type_keys(&mut self, keys: &str) {
        self.master.write_all(keys.as_bytes()).unwrap();
    }

    fn wait_for_file(&mut self, file: &Path) -> String {
        self.wait_until(|_| file.exists() && fs::metadata(file).is_ok_and(|meta| meta.len() > 0));
        std::thread::sleep(Duration::from_millis(50));
        fs::read_to_string(file).unwrap()
    }

    fn finish(mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "shell did not exit");
            pty::read_available(&self.master, &mut self.output, 20);
        }
        String::from_utf8_lossy(&self.output).into_owned()
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn prompt(output: &[u8]) -> bool {
    String::from_utf8_lossy(output).contains("READY> ")
}

fn report(root: &Path) -> PathBuf {
    root.join("report")
}

fn built() -> tempfile::TempDir {
    let root = fixture();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    root
}

#[test]
fn deferred_code_runs_after_the_first_prompt_in_its_original_order() {
    let root = built();
    let mut shell = Shell::spawn(root.path(), &["-di"], &[]);
    shell.wait_until(prompt);
    shell.type_keys(&format!("{REPORT}\r"));
    let report = shell.wait_for_file(&report(root.path()));
    assert_eq!(
        report.trim(),
        "order=beta main locals after prompt compinit alpha tool late queued alias=1 fns=111 hidden=unset locals=kept comp=_after left=0"
    );
}

#[test]
fn without_a_prompt_deferred_code_runs_in_place() {
    let root = built();
    let run = |extra: &[(&str, &str)]| {
        let file = report(root.path());
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(root.path().join("order.log"));
        let shell = Shell::spawn(root.path(), &["-di", "-c", REPORT], extra);
        shell.finish();
        fs::read_to_string(file).unwrap()
    };
    let bundle = run(&[]);
    assert_eq!(bundle, run(&[("NO_BUNDLE", "1")]));
    assert_eq!(
        bundle.trim(),
        "order=compinit alpha beta main tool late locals after alias=1 fns=111 hidden=unset locals=kept comp=_after left=0"
    );
}

#[test]
fn a_file_with_top_level_declarations_stays_in_place() {
    let root = fixture();
    let built = build(root.path());
    assert!(
        built
            .stderr
            .contains("zsh/locals.zsh: declaration without -g; not deferred"),
        "{}",
        built.stderr
    );
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(
        bundle.contains("__dz_defer_4() {\n{\nmark late"),
        "{bundle}"
    );
    assert!(!bundle.contains("__dz_defer_5"), "{bundle}");
}

#[test]
fn keys_typed_before_the_prompt_run_after_the_deferred_code() {
    let root = built();
    let typed = root.path().join("typed");
    let mut shell = Shell::spawn(root.path(), &["-di"], &[("SLOW_START", "0.3")]);
    shell.type_keys(&format!(
        "cp $HOME/order.log {}\rprint -r -- second >| {}\r",
        typed.display(),
        root.path().join("second").display()
    ));
    assert_eq!(
        shell
            .wait_for_file(&typed)
            .split_whitespace()
            .collect::<Vec<_>>(),
        [
            "beta", "main", "locals", "after", "prompt", "compinit", "alpha", "tool", "late",
            "queued"
        ]
    );
    assert_eq!(
        shell.wait_for_file(&root.path().join("second")).trim(),
        "second"
    );
}

#[test]
fn keys_typed_while_deferred_code_runs_wait_for_it() {
    let root = built();
    let typed = root.path().join("typed");
    let mut shell = Shell::spawn(root.path(), &["-di"], &[("SLOW_COMPINIT", "0.6")]);
    shell.wait_until(prompt);
    std::thread::sleep(Duration::from_millis(150));
    shell.type_keys(&format!("cp $HOME/order.log {}\r", typed.display()));
    assert_eq!(
        shell
            .wait_for_file(&typed)
            .split_whitespace()
            .collect::<Vec<_>>(),
        [
            "beta", "main", "locals", "after", "prompt", "compinit", "alpha", "tool", "late",
            "queued"
        ]
    );
}

#[test]
fn keys_typed_before_the_prompt_see_deferred_key_bindings() {
    let root = built();
    let log = root.path().join("order.log");
    let mut shell = Shell::spawn(root.path(), &["-di"], &[("SLOW_START", "0.3")]);
    shell.type_keys("\x18a\r");
    shell.wait_until(|_| fs::read_to_string(&log).is_ok_and(|log| log.contains("widget")));
}

const COMPLETION: &str = "#!/bin/sh\nprintf '%s\\n' '#compdef comptool' '' '_comptool() { print -r -- completing }' '' 'if [ \"$funcstack[1]\" = \"_comptool\" ]; then' '    _comptool \"$@\"' 'else' '    compdef _comptool comptool' 'fi'\n";

const COMPLETED: &str = "print -r -- comp=$_comps[comptool] fpath=${fpath[(I)*zshrc.completions]}; _comptool; print -r -- source=${functions_source[_comptool]:t}";

#[test]
fn completion_scripts_are_left_to_compinit_to_autoload() {
    let root = fixture();
    executable(&root.path().join("bin/comptool"), COMPLETION);
    fs::write(
        root.path().join("zsh/late.zsh"),
        "mark late\ncached_eval comptool-completion comptool --completions zsh\n(($+functions[_comptool])) && mark registered\n",
    )
    .unwrap();
    let completions = root.path().join(".cache/build/zshrc.completions");
    let dry = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .args(["--dry-run", "--config"])
        .arg(root.path().join("config.toml"))
        .home(root.path())
        .env("PATH", path(root.path()))
        .run();
    assert!(dry.success(), "{dry:?}");
    assert!(!completions.exists());
    assert!(build(root.path()).success());
    let file = fs::read_to_string(completions.join("_comptool")).unwrap();
    assert!(file.starts_with("#compdef comptool\n"), "{file}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(!bundle.contains("_comptool()"), "{bundle}");
    assert!(
        bundle.contains(&format!(
            "fpath=({} \"${{fpath[@]}}\")\n__dz_defer_",
            completions.display()
        )),
        "{bundle}"
    );

    let run = |extra: &[(&str, &str)]| {
        let _ = fs::remove_file(root.path().join("order.log"));
        let output = Shell::spawn(root.path(), &["-di", "-c", COMPLETED], extra).finish();
        let log = fs::read_to_string(root.path().join("order.log")).unwrap();
        (output, log.contains("registered"))
    };
    let (bundled, registered) = run(&[]);
    assert!(registered);
    assert!(
        bundled.contains("comp=_comptool fpath=1\r\ncompleting\r\nsource=_comptool"),
        "{bundled}"
    );
    let (sources, registered) = run(&[("NO_BUNDLE", "1")]);
    assert!(registered);
    assert!(
        sources.contains("comp=_comptool fpath=0\r\ncompleting\r\n"),
        "{sources}"
    );

    executable(
        &root.path().join("bin/comptool"),
        &COMPLETION.replace("'fi'", "'fi' 'typeset -g extra=1'"),
    );
    assert!(build(root.path()).success());
    assert!(!completions.join("_comptool").exists());
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(bundle.contains("_comptool()"), "{bundle}");
    assert!(!bundle.contains("zshrc.completions"), "{bundle}");
}

#[test]
fn a_completion_script_in_a_file_left_to_run_stays_with_its_cached_eval() {
    let root = fixture();
    executable(&root.path().join("bin/comptool"), COMPLETION);
    append(
        &root.path().join("zsh/after.zsh"),
        "cached_eval comptool-completion comptool --completions zsh\n( return 1 )\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    let after = root.path().join("zsh/after.zsh");
    assert!(
        built.stderr.contains(&format!("{}: ", after.display())),
        "{}",
        built.stderr
    );
    let completions = root.path().join(".cache/build/zshrc.completions");
    assert!(!completions.join("_comptool").exists());
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(!bundle.contains("zshrc.completions"), "{bundle}");
    assert!(bundle.contains("source \"$CONF/after.zsh\""), "{bundle}");
}

#[test]
fn code_after_a_return_queues_defers_and_writes_nothing() {
    let root = fixture();
    executable(&root.path().join("bin/comptool"), COMPLETION);
    executable(
        &root.path().join("bin/gen"),
        "#!/bin/sh\nprintf '#compdef gen\\n_gen() { : }\\n'\n",
    );
    fs::write(root.path().join("zsh/queued.zsh"), "mark queued-file\n").unwrap();
    let units = |bundle: &str| bundle.matches("unfunction __dz_defer_").count();
    let plain = units(&fs::read_to_string(built().path().join(".cache/build/zshrc.zsh")).unwrap());
    append(
        &root.path().join("zsh/after.zsh"),
        "ZSH_CACHE_DIR=\"$HOME/cache\"\nreturn\ndefer source \"$CONF/queued.zsh\"\nsource \"$CONF/late.zsh\"\ncached_eval comptool-completion comptool --completions zsh\n() {\n  gen completion >| \"$ZSH_CACHE_DIR/completions/_gen\"\n} &|\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert_eq!(units(&bundle), plain, "{bundle}");
    assert!(!bundle.contains("__dz_queued_"), "{bundle}");
    assert!(!bundle.contains("zshrc.completions"), "{bundle}");
    assert!(
        !root
            .path()
            .join(".cache/build/zshrc.completions/_comptool")
            .exists()
    );
    assert!(!root.path().join("cache/completions/_gen").exists());
}

#[test]
fn an_unrecognized_cached_eval_unloads_the_completion_scripts_of_an_earlier_build() {
    let root = fixture();
    executable(&root.path().join("bin/comptool"), COMPLETION);
    fs::write(
        root.path().join("zsh/late.zsh"),
        "mark late\ncached_eval comptool-completion comptool --completions zsh\n",
    )
    .unwrap();
    assert!(build(root.path()).success());
    let completions = root.path().join(".cache/build/zshrc.completions");
    assert!(completions.join("_comptool").is_file());
    let stamped = "print -r -- $'1\\n5.9\\nnone\\n'${(F)fpath}$'\\n\\nend' >| $ZSH_COMPDUMP.fpath";
    Shell::spawn(root.path(), &["-di", "-c", stamped], &[]).finish();
    let (dump, stamp) = (
        root.path().join(".zcompdump"),
        root.path().join(".zcompdump.fpath"),
    );
    assert!(
        fs::read_to_string(&stamp)
            .unwrap()
            .contains("zshrc.completions")
    );
    let again = build(root.path());
    assert!(again.stdout.contains("  current  "), "{again:?}");
    assert!(dump.is_file() && stamp.is_file());

    let utils = root.path().join("zsh/utils.zsh");
    let own = fs::read_to_string(&utils)
        .unwrap()
        .replace("cached_eval() {\n", "cached_eval() {\n  : own\n");
    fs::write(&utils, own).unwrap();
    let built = build(root.path());
    assert!(
        built
            .stderr
            .contains("cached_eval: unrecognized definition"),
        "{built:?}"
    );
    assert!(!completions.join("_comptool").exists());
    assert!(!dump.exists() && !stamp.exists());
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(!bundle.contains("zshrc.completions"), "{bundle}");
    let output = Shell::spawn(root.path(), &["-di", "-c", COMPLETED], &[]).finish();
    assert!(
        output.contains("comp=_comptool fpath=0\r\ncompleting\r\nsource=comptool-completion.zsh"),
        "{output}"
    );
}

#[test]
fn line_init_hooks_added_after_deferral_run_on_the_first_prompt() {
    let root = built();
    let mut shell = Shell::spawn(root.path(), &["-di"], &[]);
    shell.wait_until(prompt);
    assert_eq!(
        shell.wait_for_file(&root.path().join("line-init")).trim(),
        "ok"
    );
}

#[test]
fn a_unit_whose_key_bindings_later_code_changes_stays_in_place() {
    let root = fixture();
    let plugin = root.path().join("omz/plugins/alpha/alpha.plugin.zsh");
    append(&plugin, "bindkey '^Xq' alpha-widget\n");
    append(&root.path().join("zsh/after.zsh"), "bindkey -r '^Xq'\n");
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("2 deferred"), "{built:?}");
    for note in [
        "alpha.plugin.zsh: bindkey main ^Xq changed later; not deferred",
        "oh-my-zsh.sh: bindkey main ^Xa changed later; not deferred",
    ] {
        assert!(built.stderr.contains(note), "{}", built.stderr);
    }
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(
        bundle.contains("plugin=alpha\n() {\n{\nmark alpha"),
        "{bundle}"
    );
}

#[test]
fn a_key_compinit_binds_that_later_code_binds_keeps_the_compinit_in_place() {
    for (line, reason) in [
        ("bindkey -r '^Xa'", "bindkey main ^Xa changed later"),
        ("bindkey '^[/' undo", "bindkey main ^[/ changed later"),
        ("bindkey -v", "bindkey main * changed later"),
        (
            "zstyle ':completion:*' completer _expand _complete",
            "zstyle :completion:* completer changed later",
        ),
        (
            "zle -N complete-word _line_init_mark",
            "widget complete-word changed later",
        ),
    ] {
        let root = fixture();
        append(&root.path().join("zsh/after.zsh"), &format!("{line}\n"));
        let notes = notes(root.path());
        let note = format!("omz/oh-my-zsh.sh: {reason}; not deferred\n");
        assert!(notes.contains(&note), "{line}: {notes}");
    }
}

#[test]
fn code_that_may_end_the_shell_keeps_deferral_as_zsh_would_run_it() {
    let root = fixture();
    append(
        &root.path().join("zsh/late.zsh"),
        "[[ -n $LATE_EXIT ]] && exit 3\n",
    );
    let built = build(root.path());
    assert!(
        built
            .stderr
            .contains("zsh/late.zsh: exit or exec; not deferred"),
        "{}",
        built.stderr
    );
    let root = fixture();
    append(&root.path().join("zsh/after.zsh"), "exit 3\n");
    let built = build(root.path());
    assert!(
        built
            .stderr
            .contains("zsh/late.zsh: the shell may end later; not deferred"),
        "{}",
        built.stderr
    );
}

#[test]
fn what_is_queued_runs_before_a_statement_some_paths_reach_that_has_to_follow_it() {
    let root = fixture();
    append(
        &root.path().join("zsh/after.zsh"),
        "[[ -n $AFTER_EXIT ]] && exit 3\nif [[ -n $AFTER_CD ]]; then\n  late_fn() { print replaced }\n  mark changed\nfi\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    let after = root.path().join("zsh/after.zsh");
    for line in [5, 7] {
        let note = format!(
            "dot-zsh: {}:{line}: runs what is deferred before it when reached",
            after.display()
        );
        assert!(built.stderr.contains(&note), "{}", built.stderr);
    }
    let order = |extra: &[(&str, &str)], args: &[&str]| {
        let _ = fs::remove_file(root.path().join("order.log"));
        let _ = fs::remove_file(root.path().join("late"));
        let mut shell = Shell::spawn(root.path(), args, extra);
        if extra.iter().any(|(name, _)| *name == "AFTER_EXIT") {
            shell.finish();
        } else {
            shell.wait_until(prompt);
            shell.type_keys("mark typed; print -r -- $functions[late_fn] >| $HOME/late\r");
            shell.wait_for_file(&root.path().join("late"));
        }
        fs::read_to_string(root.path().join("order.log")).unwrap()
    };
    assert_eq!(
        order(&[("AFTER_EXIT", "1")], &["-di"]).replace('\n', " "),
        "beta main locals after compinit alpha tool late "
    );
    assert_eq!(
        order(&[("AFTER_CD", "1")], &["-di"]).replace('\n', " "),
        "beta main locals after late changed prompt compinit alpha tool queued typed "
    );
    let late = fs::read_to_string(root.path().join("late")).unwrap();
    assert_eq!(late.trim(), "print replaced");
    assert_eq!(
        order(&[], &["-di"]).replace('\n', " "),
        "beta main locals after prompt compinit alpha tool late queued typed "
    );
    let late = fs::read_to_string(root.path().join("late")).unwrap();
    assert_eq!(late.trim(), "print late");
}

const RUNS_FIRST: &str = "runs what is deferred before it when reached";

#[test]
fn the_queue_runs_before_a_statement_in_text_the_bundle_runs_once_as_written() {
    for line in [
        "if [[ -n $GO ]]; then late_fn() { : }; fi",
        "[[ -n $GO ]] && late_fn() { : }",
        "[[ -z $GO ]] || late_fn() { : }",
        "[[ -n $GO ]] && ! false && late_fn() { : }",
        "case $GO in 1) late_fn() { : } ;; esac",
        "() { [[ -n $GO ]] && late_fn() { : } }",
        "() { local other=1; [[ -n $GO ]] && late_fn() { : } }",
        "() { [[ -n $GO ]] && late_fn() { : }; local late_var=2 }",
        "setopt auto_list\n[[ -n $GO ]] && late_fn() { : }\nunsetopt auto_list",
        "setopt prompt_subst\n[[ -n $GO ]] && late_fn() { : }\nsetopt promptvars",
        "setopt multios\n[[ -n $GO ]] && late_fn() { : }",
        "[[ -n $STOP ]] && return\nlate_fn() { : }",
    ] {
        let root = fixture();
        let unit = LATE.replace("export LATE_ENV=1\n", "");
        append(&root.path().join("zsh/late.zsh"), &unit);
        append(&root.path().join("zsh/after.zsh"), &format!("{line}\n"));
        let built = build(root.path());
        assert!(built.success(), "{line}: {built:?}");
        assert!(built.stdout.contains("4 deferred"), "{line}: {built:?}");
        assert!(built.stderr.contains(RUNS_FIRST), "{line}: {built:?}");
    }
}

#[test]
fn a_unit_stays_in_place_where_running_the_queue_early_would_not_be_what_the_sources_run() {
    for line in [
        "go() { [[ -n $GO ]] && late_fn() { : } }\ngo",
        "for x in 1; do [[ -n $GO ]] && late_fn() { : }; done",
        "{ [[ -n $GO ]] && late_fn() { : } } >/dev/null",
        "print x | { [[ -n $GO ]] && late_fn() { : } }",
        "() { local late_var=2; [[ -n $GO ]] && late_fn() { : } }",
        "() { setopt local_options; [[ -n $GO ]] && late_fn() { : } }",
        "() { emulate -L zsh; [[ -n $GO ]] && late_fn() { : } }",
        "setopt ksh_arrays\n[[ -n $GO ]] && late_fn() { : }",
        "setopt auto_list\n[[ -n $GO ]] && late_fn() { : }\nsetopt $MORE",
        "setopt nomatch\n[[ -n $GO ]] && late_fn() { : }\nsetopt nonomatch",
        "set -o null_glob\n[[ -n $GO ]] && late_fn() { : }",
        "[[ -n $GO ]] && : $_ && late_fn() { : }",
        "[[ -n $GO ]] || true && late_fn() { : }",
    ] {
        let root = fixture();
        let unit = LATE.replace("export LATE_ENV=1\n", "");
        append(&root.path().join("zsh/late.zsh"), &unit);
        append(&root.path().join("zsh/after.zsh"), &format!("{line}\n"));
        let notes = notes(root.path());
        assert!(notes.contains("zsh/late.zsh: "), "{line}: {notes}");
        assert!(notes.contains("; not deferred"), "{line}: {notes}");
        assert!(!notes.contains(RUNS_FIRST), "{line}: {notes}");
    }
}

#[test]
fn only_the_units_a_statement_has_to_follow_run_before_it() {
    let root = fixture();
    append(
        &root.path().join("zsh/after.zsh"),
        "if [[ -n $GO ]]; then\n  late_fn() { print replaced }\nfi\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    assert!(built.stderr.contains(RUNS_FIRST), "{built:?}");
    let order = |extra: &[(&str, &str)]| {
        let file = report(root.path());
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(root.path().join("order.log"));
        let mut shell = Shell::spawn(root.path(), &["-di"], extra);
        shell.wait_until(prompt);
        shell.type_keys(&format!("{REPORT}\r"));
        let report = shell.wait_for_file(&file);
        report.split(" alias=").next().unwrap().to_string()
    };
    assert_eq!(
        order(&[("GO", "1")]),
        "order=beta main locals after late prompt compinit alpha tool queued"
    );
    assert_eq!(
        order(&[]),
        "order=beta main locals after prompt compinit alpha tool late queued"
    );
}

#[test]
fn a_unit_runs_with_the_compinit_before_it_when_a_later_compdef_replaces_what_it_binds() {
    let root = fixture();
    let omz = OMZ.replace("_omz_source() {\n", "omz_done=1\n_omz_source() {\n");
    fs::write(root.path().join("omz/oh-my-zsh.sh"), omz).unwrap();
    fs::write(
        root.path().join("zsh/after.zsh"),
        "mark after\nif [[ -n $GO ]]; then\n  omz_done=2\nfi\n_after() { : }\ncompdef _after shared-cmd\ndefer 'mark queued'\n",
    )
    .unwrap();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    assert!(built.stderr.contains(RUNS_FIRST), "{built:?}");
    let typed = |extra: &[(&str, &str)]| {
        let file = report(root.path());
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(root.path().join("order.log"));
        let mut shell = Shell::spawn(root.path(), &["-di"], extra);
        shell.wait_until(prompt);
        shell.type_keys(&format!("{REPORT}\r"));
        shell.wait_for_file(&file)
    };
    assert_eq!(
        typed(&[("GO", "1")]).trim(),
        "order=beta main locals after compinit alpha prompt tool late queued alias=1 fns=111 hidden=unset locals=kept comp=_after left=0"
    );
    assert_eq!(
        typed(&[]).trim(),
        "order=beta main locals after prompt compinit alpha tool late queued alias=1 fns=111 hidden=unset locals=kept comp=_after left=0"
    );
}

const REVISION: &str = "omz_rev() { print rev }\nomz_stamp=$(omz_rev)\nmark compinit\n";

#[test]
fn the_compinit_section_is_deferred_from_the_statement_after_those_later_code_keeps_in_place() {
    let root = fixture();
    let omz = OMZ.replace("mark compinit\n", REVISION);
    fs::write(root.path().join("omz/oh-my-zsh.sh"), omz).unwrap();
    append(
        &root.path().join("zsh/after.zsh"),
        "omz_rev() { print other }\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    let note = "omz/oh-my-zsh.sh: function omz_rev changed later; deferred from line 7\n";
    assert!(built.stderr.contains(note), "{built:?}");
    assert!(!built.stderr.contains("plugin.zsh: "), "{built:?}");
    let state = "print -r -- $omz_stamp $functions[omz_rev] $_comps[shared-cmd] >| $HOME/late";
    let file = root.path().join("late");
    let _ = fs::remove_file(root.path().join("order.log"));
    let mut shell = Shell::spawn(root.path(), &["-di"], &[]);
    shell.wait_until(prompt);
    shell.type_keys(&format!("{state}\r"));
    assert_eq!(
        shell.wait_for_file(&file).trim(),
        "rev \tprint other _after"
    );
    let order = fs::read_to_string(root.path().join("order.log")).unwrap();
    assert_eq!(
        order.replace('\n', " "),
        "beta main locals after prompt compinit alpha tool late queued "
    );
    let run = |extra: &[(&str, &str)]| {
        let _ = fs::remove_file(&file);
        Shell::spawn(root.path(), &["-di", "-c", state], extra).finish();
        fs::read_to_string(&file).unwrap()
    };
    assert_eq!(run(&[]).trim(), "rev \tprint other _after");
    assert_eq!(run(&[]), run(&[("NO_BUNDLE", "1")]));
}

#[test]
fn a_compinit_section_that_later_code_keeps_in_place_past_its_compinit_is_not_deferred() {
    let root = fixture();
    let omz = OMZ.replace("mark compinit\n", REVISION).replace(
        "compinit -u -d \"$ZSH_COMPDUMP\"\n",
        "compinit -u -d \"$ZSH_COMPDUMP\"\nomz_again=$(omz_rev)\n",
    );
    fs::write(root.path().join("omz/oh-my-zsh.sh"), omz).unwrap();
    append(
        &root.path().join("zsh/after.zsh"),
        "omz_rev() { print other }\n",
    );
    let notes = notes(root.path());
    let note = "omz/oh-my-zsh.sh: function omz_rev changed later; not deferred\n";
    assert!(notes.contains(note), "{notes}");
    assert!(!notes.contains("deferred from"), "{notes}");
}

#[test]
fn the_queue_run_early_keeps_the_status_and_what_defer_queued() {
    let root = fixture();
    append(
        &root.path().join("zsh/after.zsh"),
        "defer 'mark user'\n() {\n  local scratch=1\n  false\n  case $AFTER in\n    1) st=$?; seen=$_comps[shared-cmd]; late_fn() { print replaced } ;;\n  esac\n  mark \"status=$st seen=$seen\"\n}\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    assert!(built.stderr.contains(RUNS_FIRST), "{built:?}");
    let typed = |extra: &[(&str, &str)]| {
        let file = report(root.path());
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(root.path().join("order.log"));
        let mut shell = Shell::spawn(root.path(), &["-di"], extra);
        shell.wait_until(prompt);
        shell.type_keys(&format!("{REPORT}\r"));
        shell.wait_for_file(&file)
    };
    assert_eq!(
        typed(&[("AFTER", "1")]).trim(),
        "order=beta main locals after compinit alpha late status=1 seen=_after prompt tool queued user alias=1 fns=111 hidden=unset locals=kept comp=_after left=0"
    );
    assert_eq!(
        typed(&[]).trim(),
        "order=beta main locals after status= seen= prompt compinit alpha tool late queued user alias=1 fns=111 hidden=unset locals=kept comp=_after left=0"
    );
    let run = |extra: &[(&str, &str)]| {
        let file = report(root.path());
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(root.path().join("order.log"));
        let shell = Shell::spawn(root.path(), &["-di", "-c", REPORT], extra);
        shell.finish();
        fs::read_to_string(file).unwrap()
    };
    let bundle = run(&[("AFTER", "1")]);
    assert_eq!(bundle, run(&[("AFTER", "1"), ("NO_BUNDLE", "1")]));
    assert_eq!(
        bundle.trim(),
        "order=compinit alpha beta main tool late locals after status=1 seen=_after alias=1 fns=111 hidden=unset locals=kept comp=_after left=0"
    );
}

#[test]
fn a_parameter_a_unit_sets_and_later_code_reads_keeps_the_unit_in_place() {
    let root = fixture();
    append(&root.path().join("zsh/late.zsh"), "late_var=1\n");
    append(
        &root.path().join("zsh/after.zsh"),
        "print -r -- \"seen=${late_var-unset}\" > $HOME/seen\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("zsh/late.zsh: var late_var changed later; not deferred"),
        "{}",
        built.stderr
    );
    let mut shell = Shell::spawn(root.path(), &["-di"], &[]);
    shell.wait_until(prompt);
    let seen = shell.wait_for_file(&root.path().join("seen"));
    assert_eq!(seen, "seen=1\n");
}

#[test]
fn notes_that_only_follow_from_code_the_build_cannot_read_are_not_printed() {
    let root = fixture();
    append(
        &root.path().join("zsh/late.zsh"),
        "alpha_fn\neval \"$NOPE\"\nlx\n[[ -r \"$CONF\" ]] && lx\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    let late = root.path().join("zsh/late.zsh");
    let lines: Vec<&str> = built.stderr.lines().collect();
    assert!(
        lines.contains(
            &format!(
                "dot-zsh: {}:4: eval: NOPE unknown; nothing known after it",
                late.display()
            )
            .as_str()
        ),
        "{}",
        built.stderr
    );
    assert!(
        built
            .stderr
            .contains("alpha.plugin.zsh: function alpha_fn changed later; not deferred"),
        "{}",
        built.stderr
    );
    for absent in [
        "* changed later",
        "names set at runtime",
        "alias lx:",
        "alias -r:",
        "aliases: ",
    ] {
        assert!(!built.stderr.contains(absent), "{absent}: {}", built.stderr);
    }
}

#[test]
fn names_set_in_code_the_compiler_does_not_follow_keep_a_unit_in_place() {
    let root = fixture();
    append(
        &root.path().join("zsh/late.zsh"),
        "case $TERM in\n  *) late_var=1 ;;\nesac\n",
    );
    append(&root.path().join("zsh/after.zsh"), "late_var=2\n");
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("zsh/late.zsh: var late_var changed later; not deferred"),
        "{}",
        built.stderr
    );
}

#[test]
fn functions_defined_in_code_the_compiler_does_not_follow_are_known_to_later_calls() {
    let root = fixture();
    append(&root.path().join("zsh/late.zsh"), "late_var=1\n");
    append(
        &root.path().join("zsh/after.zsh"),
        "{\n  _late_set() { late_var=2 }\n} always {\n  :\n}\n_late_set\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("zsh/late.zsh: var late_var changed later; not deferred"),
        "{}",
        built.stderr
    );
}

#[test]
fn what_a_unit_sets_in_its_own_locals_does_not_keep_it_in_place() {
    let root = fixture();
    append(
        &root.path().join("zsh/late.zsh"),
        "_late_reply() { REPLY=late }\n() {\n  local REPLY\n  _late_reply || REPLY=unset\n  while false; do REPLY=loop; done\n}\n",
    );
    append(&root.path().join("zsh/after.zsh"), "REPLY=after\n");
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    assert!(!built.stderr.contains("REPLY"), "{}", built.stderr);
}

#[test]
fn a_function_set_through_the_functions_table_keeps_its_unit_in_place_when_called_later() {
    let root = fixture();
    append(
        &root.path().join("zsh/late.zsh"),
        "functions[late_table_fn]='print late'\n",
    );
    append(&root.path().join("zsh/after.zsh"), "late_table_fn\n");
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("zsh/late.zsh: function late_table_fn changed later; not deferred"),
        "{}",
        built.stderr
    );
}

#[test]
fn completion_table_writes_in_place_keep_a_deferred_compinit_in_place() {
    let root = fixture();
    let plugin = root.path().join("omz/plugins/alpha/alpha.plugin.zsh");
    append(&plugin, "_comps[alpha-cmd]=_alpha\n");
    let built = build(root.path());
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    append(
        &root.path().join("zsh/after.zsh"),
        "_comps[after-cmd]=_after\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("omz/oh-my-zsh.sh: var _comps changed later; not deferred"),
        "{}",
        built.stderr
    );
}

#[test]
fn what_loops_builtins_and_expansions_assign_keeps_a_unit_in_place() {
    for (late, name) in [
        ("for late_loop in a; do :; done", "late_loop"),
        (": ${late_default:=1}", "late_default"),
        ("print $(( late_math = 1 ))", "late_math"),
        ("(( late_arith = 1 ))", "late_arith"),
        ("read -r late_read <<< x", "late_read"),
        ("printf -v late_out %s x", "late_out"),
    ] {
        let root = fixture();
        append(&root.path().join("zsh/late.zsh"), &format!("{late}\n"));
        append(&root.path().join("zsh/after.zsh"), &format!("{name}=2\n"));
        let built = build(root.path());
        assert!(built.success(), "{built:?}");
        let note = format!("zsh/late.zsh: var {name} changed later; not deferred");
        assert!(built.stderr.contains(&note), "{late}: {}", built.stderr);
    }
}

#[test]
fn a_selected_file_in_an_arm_that_never_runs_leaves_later_units_alone() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "source \"$CONF/late.zsh\"\n",
        "never=\nif [[ -n $never ]]; then\n  source \"$CONF/late.zsh\"\nfi\nsource \"$CONF/late.zsh\"\n",
    );
    fs::write(&rc, text).unwrap();
    append(&root.path().join("zsh/late.zsh"), "late_var=1\n");
    append(&root.path().join("zsh/after.zsh"), "late_var=2\n");
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("zsh/late.zsh: var late_var changed later; not deferred"),
        "{}",
        built.stderr
    );
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(!bundle.contains("() {\n{\nmark late\n"), "{bundle}");
}

#[test]
fn functions_a_called_function_defines_are_known_to_later_calls() {
    let root = fixture();
    append(&root.path().join("zsh/late.zsh"), "late_var=1\n");
    append(
        &root.path().join("zsh/after.zsh"),
        "_after_outer() { _after_inner() { late_var=2 } }\n_after_outer\n_after_inner\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("zsh/late.zsh: var late_var changed later; not deferred"),
        "{}",
        built.stderr
    );
}

#[test]
fn a_unit_whose_zstyle_reads_or_defines_later_code_changes_stays_in_place() {
    for (late, after, note) in [
        (
            "zstyle -s ':late:tool' mode late_mode",
            "zstyle ':late:*' mode fast",
            "zsh/late.zsh: zstyle :late:* mode changed later; not deferred",
        ),
        (
            "zstyle ':late:*' mode fast",
            "zstyle -t ':late:tool' mode",
            "zsh/late.zsh: zstyle :late:tool mode changed later; not deferred",
        ),
    ] {
        let root = fixture();
        append(&root.path().join("zsh/late.zsh"), &format!("{late}\n"));
        append(&root.path().join("zsh/after.zsh"), &format!("{after}\n"));
        let built = build(root.path());
        assert!(built.success(), "{built:?}");
        assert!(built.stderr.contains(note), "{late}: {}", built.stderr);
    }
}

#[test]
fn a_function_removed_or_replaced_by_name_no_longer_runs_its_old_body() {
    for removal in [
        "functions[_after_set]=':'",
        "unfunction _after_set",
        "unset -f _after_set",
        "unset 'functions[_after_set]'",
    ] {
        let root = fixture();
        append(&root.path().join("zsh/late.zsh"), "late_var=1\n");
        append(
            &root.path().join("zsh/after.zsh"),
            &format!("_after_set() {{ late_var=2 }}\n{removal}\n_after_set\n"),
        );
        let built = build(root.path());
        assert!(built.success(), "{built:?}");
        assert!(built.stdout.contains("4 deferred"), "{removal}: {built:?}");
    }
}

#[test]
fn a_removal_in_code_that_never_runs_keeps_the_function_body() {
    let root = fixture();
    append(&root.path().join("zsh/late.zsh"), "late_var=1\n");
    append(
        &root.path().join("zsh/after.zsh"),
        "_after_flag=\n_after_set() { late_var=2 }\nif [[ -n $_after_flag ]]; then\n  unfunction _after_set\nfi\n_after_set\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("zsh/late.zsh: var late_var changed later; not deferred"),
        "{}",
        built.stderr
    );
}

#[test]
fn a_file_queued_with_defer_source_is_compiled_into_the_bundle() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "[[ -n $SLOW_START ]]",
        "queued_files=(\"$CONF/queued.zsh\")\nfor file in $queued_files; do\n  defer source \"$file\"\ndone\n[[ -n $SLOW_START ]]",
    );
    fs::write(&rc, text).unwrap();
    fs::write(
        root.path().join("zsh/queued.zsh"),
        "mark queued-file\nqueued_zero=$0\nlocal hidden_queued=1\nqueued_fn() { print -r -- ran }\nzle -N queued-widget queued_fn\n",
    )
    .unwrap();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("5 deferred"), "{built:?}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(bundle.contains("__dz_queued_1() {\n"), "{bundle}");
    assert!(
        bundle.contains("defer '__dz_queued_1; unfunction __dz_queued_1'"),
        "{bundle}"
    );
    assert!(!bundle.contains("defer source"), "{bundle}");

    let check = "print -r -- \"${${(f)\"$(<$HOME/order.log)\"}[-1]} zero=$queued_zero hidden=${hidden_queued-unset} fn=$(queued_fn) widget=$widgets[queued-widget] left=${(k)functions[(I)__dz_*]}\" >| $HOME/report";
    let run = |extra: &[(&str, &str)]| {
        let _ = fs::remove_file(report(root.path()));
        let _ = fs::remove_file(root.path().join("order.log"));
        let mut shell = Shell::spawn(root.path(), &["-di"], extra);
        shell.wait_until(prompt);
        shell.type_keys(&format!("{check}\r"));
        let report = shell.wait_for_file(&report(root.path()));
        shell.type_keys("exit\r");
        shell.finish();
        report
    };
    let bundle = run(&[]);
    assert_eq!(
        bundle.trim(),
        format!(
            "queued-file zero={} hidden=unset fn=ran widget=user:queued_fn left=",
            root.path().join("zsh/queued.zsh").display()
        )
    );
    assert_eq!(bundle, run(&[("NO_BUNDLE", "1")]));
}

#[test]
fn a_file_queued_with_defer_source_that_uses_an_alias_the_build_cannot_expand_stays_a_source() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "[[ -n $SLOW_START ]]",
        "if [[ -n $SOME_ENV ]]; then\n  alias lg='print -r -- a'\nelse\n  alias lg='print -r -- b'\nfi\ndefer source \"$CONF/queued.zsh\"\n[[ -n $SLOW_START ]]",
    );
    fs::write(&rc, text).unwrap();
    fs::write(
        root.path().join("zsh/queued.zsh"),
        "queued_says=$(lg)\nlg > $HOME/said\n",
    )
    .unwrap();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(bundle.contains("defer source "), "{bundle}");
    assert!(!bundle.contains("__dz_queued_1"), "{bundle}");
    for extra in [&[][..], &[("SOME_ENV", "1")][..]] {
        let said = |skip: &[(&str, &str)]| {
            let _ = fs::remove_file(root.path().join("said"));
            let all: Vec<(&str, &str)> = extra.iter().chain(skip).copied().collect();
            typed(root.path(), &all, "print -r -- $(<$HOME/said)")
        };
        let sources = said(&[("NO_BUNDLE", "1")]);
        assert!(sources.is_some(), "{extra:?}");
        assert_eq!(said(&[]), sources, "{extra:?}");
    }
}

const LATE: &str = "late_var=1\nlate_list=(a b)\nexport LATE_ENV=1\nsetopt auto_cd\n";

fn notes(root: &Path) -> String {
    let built = build(root);
    assert!(built.success(), "{built:?}");
    built.stderr
}

#[test]
fn later_code_that_reads_what_a_unit_sets_keeps_the_unit_in_place() {
    for line in [
        "[[ -n $late_var ]] && seen=1",
        "if (( $+late_var )); then seen=1; fi",
        "case $late_var in 1) seen=1 ;; esac",
        "[[ -v late_var ]] && seen=1",
        "(( late_var > 0 )) && seen=1",
        "integer seen=late_var",
        "seen=$#late_list",
        "seen=$(print -r -- $late_var)",
        "print -r -- $late_var | read seen",
        "( [[ -n $late_var ]] ) && seen=1",
        "(( $+functions[late_fn] )) && seen=1",
        "seen=$functions[late_fn]",
        "[[ $parameters[late_var] == scalar ]] && seen=1",
        "whence late_fn >/dev/null && seen=1",
        "seen=$(functions late_fn)",
        "typeset -p late_var >/dev/null 2>&1 && seen=1",
        "set | grep -q '^late_var' && seen=1",
        "[[ -o auto_cd ]] && seen=1",
        "seen=$options[autocd]",
        "/usr/bin/printenv LATE_ENV >/dev/null && seen=1",
        "seen=$(/usr/bin/printenv LATE_ENV)",
    ] {
        let root = fixture();
        append(&root.path().join("zsh/late.zsh"), LATE);
        append(&root.path().join("zsh/after.zsh"), &format!("{line}\n"));
        let notes = notes(root.path());
        assert!(notes.contains("zsh/late.zsh: "), "{line}: {notes}");
        assert!(notes.contains("; not deferred"), "{line}: {notes}");
    }
}

#[test]
fn later_code_that_leaves_a_unit_alone_does_not_keep_it_in_place() {
    for line in [
        "0=${(%):-%x}",
        "unset -f -m 'other_*'",
        "named() { alias \"$1\"=\"$2\" }\nnamed zz 'print z'",
        "scoped() { setopt local_options no_auto_cd; : }\nscoped",
        "has() { (( $+functions[$1] )) }\nhas mark",
        "(( $+functions[compdef] )) && compdef _after other-cmd",
    ] {
        let root = fixture();
        let unit = LATE.replace("export LATE_ENV=1\n", "");
        append(&root.path().join("zsh/late.zsh"), &unit);
        append(&root.path().join("zsh/after.zsh"), &format!("{line}\n"));
        let built = build(root.path());
        assert!(built.success(), "{line}: {built:?}");
        assert!(built.stdout.contains("4 deferred"), "{line}: {built:?}");
    }
}

#[test]
fn a_command_test_the_build_decides_reads_nothing_when_the_unit_runs() {
    let root = fixture();
    append(
        &root.path().join("zsh/late.zsh"),
        "if (( $+commands[tool] )); then\n  late_tool=1\nfi\n",
    );
    append(&root.path().join("zsh/after.zsh"), "path+=($HOME/none)\n");
    let notes = notes(root.path());
    assert!(!notes.contains("zsh/late.zsh"), "{notes}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(!bundle.contains("commands[tool]"), "{bundle}");
}

const VARYING: &str = "if [[ -n $SOME_ENV ]]; then\n  alias lg='print a'\nelse\n  alias lg='print b'\nfi\nlate_alias_fn() { lg }\n";

fn body(root: &Path, extra: &[(&str, &str)]) -> String {
    let file = root.join("body");
    let _ = fs::remove_file(&file);
    let mut shell = Shell::spawn(root, &["-di"], extra);
    shell.wait_until(prompt);
    shell.type_keys("functions late_alias_fn >| $HOME/body\r");
    let body = shell.wait_for_file(&file);
    shell.type_keys("exit\r");
    shell.finish();
    body
}

#[test]
fn a_unit_with_an_alias_the_build_cannot_expand_stays_in_place() {
    let root = fixture();
    append(&root.path().join("zsh/late.zsh"), VARYING);
    let notes = notes(root.path());
    assert!(
        notes.contains("zsh/late.zsh: aliases: not known on every path; not deferred"),
        "{notes}"
    );
    let bundle = body(root.path(), &[]);
    assert!(bundle.contains("print b"), "{bundle}");
    assert_eq!(bundle, body(root.path(), &[("NO_BUNDLE", "1")]));
}

#[test]
fn a_unit_kept_in_place_is_compiled_as_code_no_one_selected() {
    for (unit, reason) in [
        ("late_var=1\n", "var late_var changed later"),
        (VARYING, "aliases: not known on every path"),
        ("typeset late_local=1\n", "declaration without -g"),
    ] {
        let selected = fixture();
        let plain = fixture();
        for root in [&selected, &plain] {
            append(
                &root.path().join("zsh/late.zsh"),
                &format!("{VARYING}{unit}"),
            );
            append(
                &root.path().join("zsh/after.zsh"),
                "print -r -- $late_var > /dev/null\n",
            );
        }
        let config = plain.path().join("config.toml");
        let text = fs::read_to_string(&config).unwrap();
        fs::write(&config, text.replace("\"zsh/late.zsh\", ", "")).unwrap();
        let bundle = |root: &Path| {
            let text = fs::read_to_string(root.join(".cache/build/zshrc.zsh")).unwrap();
            let body: Vec<&str> = text.lines().skip(2).collect();
            body.join("\n").replace(&root.display().to_string(), "~")
        };
        let kept = notes(selected.path());
        assert!(kept.contains("zsh/late.zsh: "), "{reason}: {kept}");
        assert!(kept.contains("; not deferred"), "{reason}: {kept}");
        assert!(!notes(plain.path()).contains("zsh/late.zsh: "), "{reason}");
        assert_eq!(bundle(selected.path()), bundle(plain.path()), "{reason}");
        assert!(body(selected.path(), &[]).contains("print b"), "{reason}");
    }
}

#[test]
fn what_a_dropped_pass_learned_of_the_mode_does_not_reach_the_next_pass() {
    let selected = fixture();
    let plain = fixture();
    for root in [&selected, &plain] {
        append(&root.path().join("zsh/late.zsh"), "late_var=1\n");
        fs::write(root.path().join("zsh/extra.zsh"), "extra=1\n").unwrap();
        append(
            &root.path().join("zsh/after.zsh"),
            "dir=$CONF\n[[ \"$(emulate)\" = zsh ]] || dir=/none\nsource $dir/extra.zsh\nafter_mode() { emulate sh }\nprint -r -- $late_var > /dev/null\n",
        );
    }
    let config = plain.path().join("config.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, text.replace("\"zsh/late.zsh\", ", "")).unwrap();
    let bundle = |root: &Path| {
        let text = fs::read_to_string(root.join(".cache/build/zshrc.zsh")).unwrap();
        let body: Vec<&str> = text.lines().skip(2).collect();
        body.join("\n").replace(&root.display().to_string(), "~")
    };
    let kept = notes(selected.path());
    assert!(
        kept.contains("zsh/late.zsh: var late_var changed later"),
        "{kept}"
    );
    notes(plain.path());
    let plain = bundle(plain.path());
    assert!(!plain.contains("source $dir/extra.zsh"), "{plain}");
    assert_eq!(bundle(selected.path()), plain);
}

#[test]
fn a_unit_whose_status_the_next_statement_reads_stays_in_place() {
    let root = fixture();
    append(&root.path().join("zsh/late.zsh"), "false\n");
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "source \"$CONF/late.zsh\"\n",
        "source \"$CONF/late.zsh\"\nprint -r -- \"status=$?\" > $HOME/seen\n",
    );
    fs::write(&rc, text).unwrap();
    let notes = notes(root.path());
    assert!(
        notes.contains("zsh/late.zsh: its status is read; not deferred"),
        "{notes}"
    );
    let mut shell = Shell::spawn(root.path(), &["-di"], &[]);
    shell.wait_until(prompt);
    let seen = shell.wait_for_file(&root.path().join("seen"));
    assert_eq!(seen, "status=1\n");
}

#[test]
fn a_status_read_through_a_function_or_in_a_loop_written_out_keeps_the_unit_in_place() {
    for (from, to) in [
        (
            "source \"$CONF/late.zsh\"\n",
            "seen_status() { print -r -- \"status=$?\" > $HOME/seen }\nsource \"$CONF/late.zsh\"\nseen_status\n",
        ),
        (
            "source \"$CONF/late.zsh\"\n",
            "for late in \"$CONF/late.zsh\"; do\n  source $late\n  late_status=$?\ndone\nprint -r -- \"status=$late_status\" > $HOME/seen\n",
        ),
    ] {
        let root = fixture();
        append(&root.path().join("zsh/late.zsh"), "false\n");
        let rc = root.path().join("zsh/rc.zsh");
        let text = fs::read_to_string(&rc).unwrap().replace(from, to);
        fs::write(&rc, text).unwrap();
        let notes = notes(root.path());
        let note = "zsh/late.zsh: its status is read; not deferred";
        assert!(notes.contains(note), "{to}: {notes}");
        let mut shell = Shell::spawn(root.path(), &["-di"], &[]);
        shell.wait_until(prompt);
        let seen = shell.wait_for_file(&root.path().join("seen"));
        assert_eq!(seen, "status=1\n", "{to}");
    }
}

#[test]
fn code_queued_before_a_unit_that_changes_what_the_unit_sets_keeps_the_unit_in_place() {
    let queued_first = |code: &str| {
        let root = fixture();
        let rc = root.path().join("zsh/rc.zsh");
        let text = fs::read_to_string(&rc).unwrap().replace(
            "source \"$CONF/late.zsh\"\n",
            &format!("defer {code}\nsource \"$CONF/late.zsh\"\n"),
        );
        fs::write(&rc, text).unwrap();
        notes(root.path())
    };
    let changed = queued_first("'late_fn() { print queued }'");
    assert!(
        changed.contains("zsh/late.zsh: function late_fn changed later; not deferred"),
        "{changed}"
    );
    let asked = queued_first("'(( $+functions[late_fn] )) && mark early'");
    assert!(
        asked.contains("zsh/late.zsh: function late_fn changed later; not deferred"),
        "{asked}"
    );
    let unread = queued_first("\"$LATER_CODE\"");
    assert!(unread.contains("zsh/late.zsh: "), "{unread}");
    let apart = queued_first("'mark early'");
    assert!(!apart.contains("zsh/late.zsh"), "{apart}");
}

#[test]
fn completion_scripts_are_inlined_when_the_compinit_section_stays_in_place() {
    let root = fixture();
    executable(&root.path().join("bin/comptool"), COMPLETION);
    fs::write(
        root.path().join("zsh/late.zsh"),
        "mark late\ncached_eval comptool-completion comptool --completions zsh\n",
    )
    .unwrap();
    append(
        &root.path().join("zsh/after.zsh"),
        "typeset -g bound=$#_comps\n",
    );
    let stderr = notes(root.path());
    let omz = root.path().join("omz/oh-my-zsh.sh");
    assert!(
        stderr.contains(&format!(
            "dot-zsh: {}: var _comps changed later; not deferred\n",
            omz.display()
        )),
        "{stderr}"
    );
    let completions = root.path().join(".cache/build/zshrc.completions");
    assert!(!completions.join("_comptool").exists());
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(!bundle.contains("zshrc.completions"), "{bundle}");
    assert!(bundle.contains("_comptool()"), "{bundle}");
    let run = |extra: &[(&str, &str)]| {
        Shell::spawn(root.path(), &["-di", "-c", COMPLETED], extra).finish()
    };
    let expected = "comp=_comptool fpath=0\r\ncompleting\r\n";
    let (bundled, sources) = (run(&[]), run(&[("NO_BUNDLE", "1")]));
    assert!(bundled.contains(expected), "{bundled}");
    assert!(sources.contains(expected), "{sources}");
}

const SCRIPT: &str = "cached_eval comptool-completion comptool --completions zsh\n";

fn left_to_compinit(file: &str, text: &str) -> (tempfile::TempDir, bool, String) {
    let root = fixture();
    executable(&root.path().join("bin/comptool"), COMPLETION);
    append(&root.path().join(file), text);
    let stderr = notes(root.path());
    let script = root.path().join(".cache/build/zshrc.completions/_comptool");
    let placed = script.exists();
    (root, placed, stderr)
}

fn bound(root: &Path, extra: &[(&str, &str)]) -> String {
    let file = root.join("bound");
    let _ = fs::remove_file(&file);
    let mut shell = Shell::spawn(root, &["-di"], extra);
    shell.wait_until(prompt);
    shell.type_keys("print -r -- $_comps[comptool] >| $HOME/bound\r");
    let bound = shell.wait_for_file(&file);
    shell.type_keys("exit\r");
    shell.finish();
    bound
}

#[test]
fn a_completion_script_is_inlined_when_code_since_the_compinit_section_touches_what_it_sets() {
    for before in [
        "_other() { : }\ncompdef _other comptool\n",
        "mark \"bound=$_comps[comptool]\"\n",
        "[[ -n $_comps[comptool] ]] && mark bound\n",
        "mark \"bound=${#${(k)_comps}}\"\n",
        "_comptool() { : }\n",
        "(( $+functions[_comptool] )) && mark defined\n",
    ] {
        for file in ["zsh/late.zsh", "zsh/after.zsh"] {
            let (_, placed, stderr) = left_to_compinit(file, &format!("{before}{SCRIPT}"));
            assert!(!placed, "{file} {before} {stderr}");
        }
    }
    for before in [
        "_other() { : }\ncompdef _other othertool\n",
        "mark \"bound=$_comps[othertool]\"\n",
        "_othertool() { : }\n",
    ] {
        let (_, placed, stderr) = left_to_compinit("zsh/late.zsh", &format!("{before}{SCRIPT}"));
        assert!(placed, "{before} {stderr}");
    }
    let (root, _, _) = left_to_compinit(
        "zsh/after.zsh",
        &format!("_other() {{ : }}\ncompdef _other comptool\n{SCRIPT}"),
    );
    assert_eq!(bound(root.path(), &[]), "_comptool\n");
    assert_eq!(bound(root.path(), &[("NO_BUNDLE", "1")]), "_comptool\n");
}

#[test]
fn a_completion_script_startup_uses_after_it_keeps_the_compinit_section_in_place() {
    for after in [
        "(( $+functions[_comptool] )) && mark defined\n",
        "mark \"body=$functions[_comptool]\"\n",
        "_comptool\n",
        "_comptool() { : }\n",
    ] {
        let (root, placed, stderr) = left_to_compinit("zsh/after.zsh", &format!("{SCRIPT}{after}"));
        let omz = root.path().join("omz/oh-my-zsh.sh");
        assert!(!placed, "{after} {stderr}");
        assert!(
            stderr.contains(&format!(
                "dot-zsh: {}: function _comptool changed later; not deferred\n",
                omz.display()
            )),
            "{after} {stderr}"
        );
    }
    let script = format!("{SCRIPT}cached_eval comptool2-completion comptool2 --completions zsh\n");
    let root = fixture();
    executable(&root.path().join("bin/comptool"), COMPLETION);
    executable(
        &root.path().join("bin/comptool2"),
        &COMPLETION.replace("completing", "second"),
    );
    append(&root.path().join("zsh/late.zsh"), &script);
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(bundle.contains("print -r -- second"), "{built:?} {bundle}");
    assert!(!bundle.contains("print -r -- completing"), "{built:?}");
}

#[test]
fn a_file_oh_my_zsh_sources_is_deferred_when_files_names_it() {
    let root = fixture();
    let config = root.path().join("config.toml");
    let text = fs::read_to_string(&config).unwrap().replace(
        "\"zsh/late.zsh\"",
        "\"omz/plugins/beta/beta.plugin.zsh\", \"zsh/late.zsh\"",
    );
    fs::write(&config, text).unwrap();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("5 deferred"), "{built:?}");
    let typed = root.path().join("typed");
    let mut shell = Shell::spawn(root.path(), &["-di"], &[]);
    shell.wait_until(prompt);
    shell.type_keys(&format!("cp $HOME/order.log {}\r", typed.display()));
    let order = shell.wait_for_file(&typed);
    assert_eq!(
        order.split_whitespace().collect::<Vec<_>>(),
        [
            "main", "locals", "after", "prompt", "compinit", "alpha", "beta", "tool", "late",
            "queued"
        ]
    );
}

fn typed(root: &Path, extra: &[(&str, &str)], check: &str) -> Option<String> {
    let file = report(root);
    let _ = fs::remove_file(&file);
    let mut shell = Shell::spawn(root, &["-di"], extra);
    shell.wait_until(prompt);
    shell.type_keys(&format!("{check} >| $HOME/report\r"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !file.exists() && Instant::now() < deadline {
        pty::read_available(&shell.master, &mut shell.output, 20);
    }
    pty::read_available(&shell.master, &mut shell.output, 50);
    let _ = shell.child.kill();
    while shell.child.try_wait().unwrap().is_none() {
        pty::read_available(&shell.master, &mut shell.output, 20);
    }
    fs::read_to_string(&file).ok()
}

fn early(root: &Path, unit: &str) {
    fs::write(root.join("zsh/early.zsh"), unit).unwrap();
    let config = root.join("config.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        text.replace("files = [", "files = [\"zsh/early.zsh\", "),
    )
    .unwrap();
    let rc = root.join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "source \"$ZSH/oh-my-zsh.sh\"\n",
        "source \"$CONF/early.zsh\"\nsource \"$ZSH/oh-my-zsh.sh\"\n",
    );
    fs::write(&rc, text).unwrap();
}

#[test]
fn a_unit_before_a_deferred_compinit_does_not_meet_the_compdef_that_queues() {
    let root = fixture();
    early(
        root.path(),
        "_early() { : }\n(( $+functions[compdef] )) && compdef _early early-cmd\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    let check = "print -r -- comp=${_comps[early-cmd]-unset}";
    let sources = typed(root.path(), &[("NO_BUNDLE", "1")], check);
    assert_eq!(sources.as_deref(), Some("comp=unset\n"));
    assert_eq!(typed(root.path(), &[], check), sources);
}

#[test]
fn code_queued_before_a_compinit_that_binds_a_completion_keeps_the_compinit_in_place() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "source \"$ZSH/oh-my-zsh.sh\"\n",
        "defer 'compdef _files early-cmd'\nsource \"$ZSH/oh-my-zsh.sh\"\n",
    );
    fs::write(&rc, text).unwrap();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    let note = "omz/oh-my-zsh.sh: function compdef changed later; not deferred\n";
    assert!(built.stderr.contains(note), "{built:?}");
    let check = "print -r -- comp=${_comps[early-cmd]-unset}";
    let sources = typed(root.path(), &[("NO_BUNDLE", "1")], check);
    assert_eq!(sources.as_deref(), Some("comp=_files\n"));
    assert_eq!(typed(root.path(), &[], check), sources);
}

#[test]
fn a_compdef_that_queues_met_from_the_queue_goes_behind_the_compinit_and_ends() {
    let root = fixture();
    early(root.path(), "early_bind\n");
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "source \"$CONF/early.zsh\"\n",
        "early_bind() { : }\n_swap() {\n  early_bind() { compdef -e 'mark bound' early-cmd }\n  precmd_functions=(${precmd_functions:#_swap})\n}\nprecmd_functions+=(_swap)\nsource \"$CONF/early.zsh\"\n",
    );
    fs::write(&rc, text).unwrap();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("5 deferred"), "{built:?}");
    let check = "print -r -- comp=${_comps[early-cmd]-unset} left=${#_defer_queue}";
    let bundle = typed(root.path(), &[], check);
    assert_eq!(bundle.as_deref(), Some("comp=mark bound left=0\n"));
}

#[test]
fn an_entry_that_returns_or_fails_leaves_the_queue_like_any_other() {
    let root = fixture();
    append(&root.path().join("zsh/late.zsh"), "false\n");
    append(
        &root.path().join("zsh/after.zsh"),
        "defer 'return 3'\ndefer 'mark returned'\n_strict() {\n  setopt err_return\n  precmd_functions=(${precmd_functions:#_strict})\n}\nprecmd_functions+=(_strict)\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(built.stdout.contains("4 deferred"), "{built:?}");
    let check = "print -r -- ${${(f)\"$(<$HOME/order.log)\"}[-2,-1]} left=${#_defer_queue}";
    for extra in [&[][..], &[("NO_BUNDLE", "1")][..]] {
        let _ = fs::remove_file(root.path().join("order.log"));
        let ran = typed(root.path(), extra, check);
        assert_eq!(
            ran.as_deref(),
            Some("queued returned left=0\n"),
            "{extra:?}"
        );
    }
}

#[test]
fn a_unit_that_can_tell_it_was_queued_stays_in_place() {
    for (unit, reason) in [
        ("export GPG_TTY=$(tty)\n", "uses the terminal"),
        ("[[ -t 0 ]] && late_tty=1\n", "uses the terminal"),
        ("stty -ixon\n", "uses the terminal"),
        ("set -- a b c\n", "sets the positional parameters"),
        ("argv=(a b)\n", "sets the positional parameters"),
        ("shift\n", "sets the positional parameters"),
        ("TRAPEXIT() { : }\n", "TRAPEXIT"),
        ("late_buf=$BUFFER\n", "reads BUFFER"),
        ("late_left=$#_defer_queue\n", "reads _defer_queue"),
        ("zle && late_zle=1\n", "reads zle"),
        ("late_flags=$-\n", "reads option monitor"),
        (
            "late_shown=${(%)PS4}\n",
            "reads a prompt not written where it is expanded",
        ),
    ] {
        let root = fixture();
        append(&root.path().join("zsh/late.zsh"), unit);
        let notes = notes(root.path());
        let note = format!("zsh/late.zsh: {reason}; not deferred\n");
        assert!(notes.contains(&note), "{unit}: {notes}");
    }
    for unit in [
        "late_ctx=$ZSH_EVAL_CONTEXT\n",
        "late_stack=$funcstack\n",
        "late_line=$LINENO\n",
        "late_at=${(%):-%i}\n",
        "print -P '%N' >/dev/null\n",
    ] {
        let root = fixture();
        append(&root.path().join("zsh/late.zsh"), unit);
        let built = build(root.path());
        let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
        let sourced = bundle.contains("\nsource \"$CONF/late.zsh\"\n");
        assert!(built.success() && sourced, "{unit}: {built:?}\n{bundle}");
        assert!(!bundle.contains("defer 'source"), "{unit}: {bundle}");
    }
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "source \"$CONF/late.zsh\"\n",
        "setopt warn_create_global\nsource \"$CONF/late.zsh\"\n",
    );
    fs::write(&rc, text).unwrap();
    let notes = notes(root.path());
    let note = "zsh/late.zsh: warn_create_global may be set; not deferred\n";
    assert!(notes.contains(note), "{notes}");
}

#[test]
fn a_unit_that_names_the_terminal_gets_it_as_in_the_sources() {
    let root = fixture();
    append(&root.path().join("zsh/late.zsh"), "export GPG_TTY=$(tty)\n");
    assert!(build(root.path()).success());
    let check = "print -r -- tty=$GPG_TTY";
    for extra in [&[("NO_BUNDLE", "1")][..], &[][..]] {
        let named = (0..3).find_map(|_| typed(root.path(), extra, check));
        let terminal = named
            .as_deref()
            .is_some_and(|tty| tty.starts_with("tty=/dev/"));
        assert!(terminal, "{extra:?}: {named:?}");
    }
}

#[test]
fn a_unit_that_sets_what_all_later_code_goes_by_stays_in_place() {
    for (unit, reason) in [
        ("IFS=,\n", "changes IFS"),
        ("export LC_ALL=C\n", "changes LC_ALL"),
        ("cd /\n", "changes the directory"),
        ("umask 077\n", "changes umask"),
        ("ulimit -n 1024\n", "changes limits"),
        ("setopt extended_glob\n", "changes option extendedglob"),
        ("emulate zsh\n", "changes option *"),
        ("emulate sh -c 'late_code=1'\n", "emulate -c"),
        (
            "ttyctl -f\n",
            "runs ttyctl, which the build keeps no account of",
        ),
    ] {
        let root = fixture();
        append(&root.path().join("zsh/late.zsh"), unit);
        let notes = notes(root.path());
        let note = format!("zsh/late.zsh: {reason}; not deferred\n");
        assert!(notes.contains(&note), "{unit}: {notes}");
    }
}

#[test]
fn later_code_that_sets_what_every_unit_goes_by_keeps_the_units_in_place() {
    for (line, reason) in [
        ("IFS=,", "var IFS changed later"),
        ("TZ=UTC", "var TZ changed later"),
        ("cd /", "var PWD changed later"),
        ("umask 077", "setting umask changed later"),
        ("unlimit", "setting limits changed later"),
        ("ttyctl -f", "setting ttyctl changed later"),
        ("setopt extended_glob", "option extendedglob changed later"),
        ("unsetopt multios", "option multios changed later"),
        ("setopt $MORE", "option * changed later"),
        ("disable which", "setting builtins changed later"),
    ] {
        let root = fixture();
        append(&root.path().join("zsh/after.zsh"), &format!("{line}\n"));
        let notes = notes(root.path());
        let note = format!("zsh/late.zsh: {reason}; not deferred\n");
        assert!(notes.contains(&note), "{line}: {notes}");
    }
    for line in [
        "setopt multios",
        "setopt auto_list hist_verify no_beep",
        "setopt extended_glob\nsetopt extendedglob",
        "IFS=, read -r late_first late_rest <<< a,b",
        "umask >/dev/null",
        "print -r -- $IFS >/dev/null",
    ] {
        let root = fixture();
        append(&root.path().join("zsh/after.zsh"), &format!("{line}\n"));
        let built = build(root.path());
        let kept = line.starts_with("setopt extended_glob");
        let expected = if kept { "0 deferred" } else { "4 deferred" };
        assert!(built.stdout.contains(expected), "{line}: {built:?}");
    }
}

#[test]
fn later_code_that_uses_what_a_unit_leaves_for_it_keeps_the_unit_in_place() {
    for (unit, line, reason) in [
        (
            "autoload -Uz add-zsh-hook\n",
            "late_hook() { : }\nadd-zsh-hook chpwd late_hook",
            "function add-zsh-hook changed later",
        ),
        (
            "alias late_al='print -r -- aliased'\n",
            "typeset -g seen=$(late_al)",
            "alias late_al changed later",
        ),
        (
            "late_var=1\n",
            "trap 'seen=$late_var' USR1",
            "var late_var changed later",
        ),
        (
            "path=($HOME/tools $path)\n",
            "add_path $HOME/bin",
            "var path changed later",
        ),
        (
            "TRAPUSR1() { : }\n",
            "trap - USR1",
            "function TRAPUSR1 changed later",
        ),
        (
            "typeset -g late_n=2\n",
            "let 'seen = late_n + 1'",
            "var late_n changed later",
        ),
        (
            "bindkey -N late-map\n",
            "bindkey -A late-map main",
            "bindkey late-map * changed later",
        ),
        (
            "alias late_al='print -r -- aliased'\n",
            "cat <(late_al) | read seen",
            "alias late_al changed later",
        ),
        (
            "alias late_al='print -r -- aliased'\n",
            "alias other_al='late_al'\ntypeset -g seen=$(other_al)",
            "alias late_al changed later",
        ),
        (
            "alias -g LATE_G='global-value'\n",
            "typeset -ga seen\nseen=(LATE_G)",
            "alias LATE_G changed later",
        ),
        (
            "alias -g LATE_G='global-value'\n",
            "other_fn() { print -r -- x > LATE_G }",
            "alias LATE_G changed later",
        ),
        (
            "export LATE_ENV=1\n",
            "typeset -g seen=$(cat =(printenv LATE_ENV))",
            "exported variable * changed later",
        ),
        (
            "zmodload zsh/regex\n",
            "[[ $HOME -regex-match / ]] && typeset -g seen=1",
            "module zsh/regex changed later",
        ),
        (
            "typeset -ga late_out=(b)\n",
            "typeset -ga seen=(a b)\nseen=(${seen:|late_out})",
            "var late_out changed later",
        ),
        (
            "typeset -g late_n=1\n",
            "typeset -g seen=abc\nseen=${seen:0:(late_n)}",
            "var late_n changed later",
        ),
    ] {
        let root = fixture();
        let rc = root.path().join("zsh/rc.zsh");
        let text = fs::read_to_string(&rc)
            .unwrap()
            .replace("[[ -n $SLOW_START ]] && sleep $SLOW_START\n", "");
        fs::write(&rc, text).unwrap();
        append(&root.path().join("zsh/late.zsh"), unit);
        append(&root.path().join("zsh/after.zsh"), &format!("{line}\n"));
        let notes = notes(root.path());
        let note = format!("zsh/late.zsh: {reason}; not deferred\n");
        assert!(notes.contains(&note), "{line}: {notes}");
    }
}

#[test]
fn a_unit_that_adds_to_fpath_before_compinit_runs_is_seen_by_it() {
    let mut missed = Vec::new();
    for compinit in ["compinit = true", "compinit = false"] {
        let root = fixture();
        early(root.path(), "fpath=($HOME/zsh/comp $fpath)\n");
        fs::create_dir_all(root.path().join("zsh/comp")).unwrap();
        fs::write(
            root.path().join("zsh/comp/_mytool"),
            "#compdef mytool\n_mytool() { : }\n",
        )
        .unwrap();
        let config = root.path().join("config.toml");
        let text = fs::read_to_string(&config).unwrap();
        fs::write(&config, text.replace("compinit = true", compinit)).unwrap();
        let built = build(root.path());
        assert!(built.success(), "{compinit}: {built:?}");
        let check = "print -r -- comp=${_comps[mytool]-unset}";
        let bundle = typed(root.path(), &[], check);
        let _ = fs::remove_file(root.path().join(".zcompdump"));
        let sources = typed(root.path(), &[("NO_BUNDLE", "1")], check);
        assert_eq!(sources.as_deref(), Some("comp=_mytool\n"), "{compinit}");
        if bundle != sources {
            missed.push((compinit, bundle));
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn later_code_that_uses_what_a_unit_loads_copies_or_names_keeps_the_unit_in_place() {
    let mut deferred = Vec::new();
    for (unit, line) in [
        (
            "zmodload zsh/datetime\n",
            "typeset -g started=$EPOCHSECONDS",
        ),
        (
            "zmodload zsh/complist\n",
            "bindkey -M menuselect '^M' .accept-line",
        ),
        ("fpath=($HOME/zsh/fn $fpath)\n", "autoload -Uz +X late_auto"),
        ("late_fn() { : }\n", "functions -c late_fn late_copy"),
        (
            "late_w() { : }\nzle -N late-widget late_w\n",
            "zle -A late-widget late-alias",
        ),
        ("hash -d late=/usr/share\n", "typeset -g where=~late/zsh"),
        (
            "typeset -g late_at=2\n",
            "late_arr=(a b c); typeset -g picked=$late_arr[late_at]",
        ),
    ] {
        let root = fixture();
        append(&root.path().join("zsh/late.zsh"), unit);
        append(&root.path().join("zsh/after.zsh"), &format!("{line}\n"));
        let notes = notes(root.path());
        if !(notes.contains("zsh/late.zsh: ") && notes.contains("; not deferred")) {
            deferred.push(line);
        }
    }
    assert!(deferred.is_empty(), "{deferred:#?}");
}

#[test]
fn a_completion_script_on_one_path_only_stays_with_its_cached_eval() {
    let mut bound_anyway = Vec::new();
    for text in [
        "if [[ -n $WANT_TOOL ]]; then\n  cached_eval comptool-completion comptool --completions zsh\nfi\n",
        "[[ -n $WANT_TOOL ]] || return\ncached_eval comptool-completion comptool --completions zsh\n",
    ] {
        let (root, _, _) = left_to_compinit("zsh/after.zsh", text);
        let sources = bound(root.path(), &[("NO_BUNDLE", "1")]);
        assert_eq!(sources, "\n", "{text}");
        if bound(root.path(), &[]) != sources {
            bound_anyway.push(text);
        }
    }
    assert!(bound_anyway.is_empty(), "{bound_anyway:#?}");
}

#[test]
fn a_unit_runs_when_later_code_turns_zle_off() {
    let root = fixture();
    append(&root.path().join("zsh/after.zsh"), "unsetopt zle\n");
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    let check = "print -r -- late=$+functions[late_fn]";
    let sources = typed(root.path(), &[("NO_BUNDLE", "1")], check);
    assert_eq!(sources.as_deref(), Some("late=1\n"));
    assert_eq!(typed(root.path(), &[], check), sources);
}

#[test]
fn a_unit_in_a_global_startup_file_that_later_code_keeps_in_place_ends_the_build() {
    let root = tree_pairs(&[
        (
            "zsh/env.zsh",
            "# dot-zsh: omit\n[[ -o interactive && -o global_rcs && -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.rcs.zsh ]] && source $HOME/.cache/build/zshrc.rcs.zsh\n",
        ),
        (
            "zsh/rc.zsh",
            "# dot-zsh: omit\nif [[ -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.zsh ]]; then\n  source $HOME/.cache/build/zshrc.zsh\n  return\nfi\nseen=$late_var\n",
        ),
        ("zsh/late.zsh", "late_var=1\n"),
    ]);
    let home = root.path();
    fs::create_dir_all(home.join("sys")).unwrap();
    fs::write(
        home.join("sys/zshrc"),
        format!("source {}\n", home.join("zsh/late.zsh").display()),
    )
    .unwrap();
    fs::write(
        home.join("config.toml"),
        format!(
            "output = \".cache/build\"\nambient = [\"HOME\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\nenv = [\"zsh/env.zsh\"]\nsystem = true\n\n[system]\ndir = \"{}\"\nambient = [\"HOME\"]\n\n[defer]\nfiles = [\"zsh/late.zsh\"]\n",
            home.join("sys").display()
        ),
    )
    .unwrap();
    let notes = home.join("notes");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(home.join("config.toml"))
        .env_clear()
        .envs(environment(home))
        .env("PATH", "/usr/bin:/bin")
        .stdout(std::process::Stdio::null())
        .stderr(fs::File::create(&notes).unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(status) => break status,
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the build did not end");
            }
        }
    };
    let notes = fs::read_to_string(notes).unwrap();
    assert!(status.success(), "{notes}");
    assert!(
        notes.contains("zsh/late.zsh: var late_var changed later; not deferred"),
        "{notes}"
    );
}

#[test]
fn a_second_deferred_compinit_sees_fpath_as_of_its_own_place() {
    let root = fixture();
    append(
        &root.path().join("zsh/late.zsh"),
        "compinit -u -d \"$ZSH_COMPDUMP\"\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    let check = "print -r -- ${${(f)\"$(<$HOME/.zcompdump)\"}[1]}";
    let sources = typed(root.path(), &[("NO_BUNDLE", "1")], check);
    assert!(
        sources
            .as_deref()
            .is_some_and(|files| files.starts_with("#files: ") && !files.starts_with("#files: 0\t")),
        "{sources:?}"
    );
    assert_eq!(typed(root.path(), &[], check), sources);
}

#[test]
fn has_cmd_of_a_name_the_build_does_not_know_reads_the_search_path() {
    for test in ["(( $+commands[$SOME_TOOL] ))", "has_cmd $SOME_TOOL"] {
        let root = fixture();
        let rc = root.path().join("zsh/rc.zsh");
        let text = fs::read_to_string(&rc)
            .unwrap()
            .replace("[[ -n $SLOW_START ]] && sleep $SLOW_START\n", "");
        fs::write(&rc, text).unwrap();
        append(
            &root.path().join("zsh/late.zsh"),
            "path=($HOME/tools $path)\n",
        );
        append(
            &root.path().join("zsh/after.zsh"),
            &format!("{test} && typeset -g found=1\n"),
        );
        let notes = notes(root.path());
        assert!(
            notes.contains("zsh/late.zsh: var path changed later; not deferred"),
            "{test}: {notes}"
        );
    }
}
