#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

use std::fs;
use std::path::Path;

mod support;

use support::{Bin, Ran, UTILS, tree_pairs};

const RC: &str = r#"# dot-zsh: omit
if [[ -z $DOT_ZSH_SKIP && -r $HOME/.cache/build/zshrc.zsh ]]; then
  source $HOME/.cache/build/zshrc.zsh
  return
fi
source "$CONF/utils.zsh"
extra_widget() { : }
[[ -n $EXTRA_WIDGET ]] && zle -N extra-widget extra_widget
zsh_plugin_sources=("$CONF/autosuggest.zsh")
for file in $zsh_plugin_sources; do
  defer source "$file"
done
"#;

const PLUGIN: &str = r#"typeset -g ZSH_AUTOSUGGEST_ORIGINAL_WIDGET_PREFIX=autosuggest-orig-
typeset -ga ZSH_AUTOSUGGEST_CLEAR_WIDGETS=(history-search-forward)
typeset -ga ZSH_AUTOSUGGEST_IGNORE_WIDGETS=('orig-*' beep 'zle-*')
_zsh_autosuggest_invoke_original_widget() {
  (( $# )) || return 0
  local original_widget_name=$1
  shift
  (( ${+widgets[$original_widget_name]} )) && zle $original_widget_name -- $@
}
_zsh_autosuggest_widget_clear() { _zsh_autosuggest_invoke_original_widget $@ }
_zsh_autosuggest_widget_modify() { _zsh_autosuggest_invoke_original_widget $@ }
_zsh_autosuggest_incr_bind_count() {
  typeset -gi bind_count=$((_ZSH_AUTOSUGGEST_BIND_COUNTS[$1]+1))
  _ZSH_AUTOSUGGEST_BIND_COUNTS[$1]=$bind_count
}
_zsh_autosuggest_bind_widget() {
  typeset -gA _ZSH_AUTOSUGGEST_BIND_COUNTS
  local widget=$1 autosuggest_action=$2 prefix=$ZSH_AUTOSUGGEST_ORIGINAL_WIDGET_PREFIX
  local -i bind_count
  print -r -- ${DOT_ZSH_SKIP:-bundle} >> $HOME/bind.log
  case $widgets[$widget] in
    user:_zsh_autosuggest_(bound|orig)_*)
      bind_count=$((_ZSH_AUTOSUGGEST_BIND_COUNTS[$widget]))
      ;;
    user:*)
      _zsh_autosuggest_incr_bind_count $widget
      zle -N $prefix$bind_count-$widget ${widgets[$widget]#*:}
      ;;
    builtin)
      _zsh_autosuggest_incr_bind_count $widget
      eval "_zsh_autosuggest_orig_${(q)widget}() { zle .${(q)widget} }"
      zle -N $prefix$bind_count-$widget _zsh_autosuggest_orig_$widget
      ;;
    completion:*)
      _zsh_autosuggest_incr_bind_count $widget
      eval "zle -C $prefix$bind_count-${(q)widget} ${${(s.:.)widgets[$widget]}[2,3]}"
      ;;
  esac
  eval "_zsh_autosuggest_bound_${bind_count}_${(q)widget}() {
    _zsh_autosuggest_widget_$autosuggest_action $prefix$bind_count-${(q)widget} \$@
  }"
  zle -N -- $widget _zsh_autosuggest_bound_${bind_count}_$widget
}
_zsh_autosuggest_bind_widgets() {
  emulate -L zsh
  local widget
  local ignore_widgets=(.\* _\* $ZSH_AUTOSUGGEST_ORIGINAL_WIDGET_PREFIX\* $ZSH_AUTOSUGGEST_IGNORE_WIDGETS)
  for widget in ${${(f)"$(builtin zle -la)"}:#${(j:|:)~ignore_widgets}}; do
    if [[ -n ${ZSH_AUTOSUGGEST_CLEAR_WIDGETS[(r)$widget]} ]]; then
      _zsh_autosuggest_bind_widget $widget clear
    else
      _zsh_autosuggest_bind_widget $widget modify
    fi
  done
}
_zsh_autosuggest_start() {
  add-zsh-hook -d precmd _zsh_autosuggest_start
  _zsh_autosuggest_bind_widgets
}
autoload -Uz add-zsh-hook
add-zsh-hook precmd _zsh_autosuggest_start
"#;

fn fixture() -> tempfile::TempDir {
    tree_pairs(&[
        (
            "config.toml",
            "output = \".cache/build\"\nambient = [\"HOME\", \"EXTRA_WIDGET\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\nenv = [\"zsh/env.zsh\"]\n",
        ),
        (
            "zsh/env.zsh",
            "export CONF=\"$HOME/zsh\"\nexport XDG_CACHE_HOME=\"$HOME/.cache\"\n",
        ),
        ("zsh/rc.zsh", RC),
        ("zsh/utils.zsh", UTILS),
        ("zsh/autosuggest.zsh", PLUGIN),
        (".zshenv", "source $HOME/zsh/env.zsh\n"),
        (".zshrc", "source $HOME/zsh/rc.zsh\n"),
    ])
}

fn dot_zsh(root: &Path, args: &[&str], extra: &[(&str, &str)]) -> Ran {
    let mut command = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .args(args)
        .home(root)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("TERM_PROGRAM")
        .env_remove("EXTRA_WIDGET");
    for (name, value) in extra {
        command = command.env(name, value);
    }
    command.run()
}

fn bound(root: &Path) -> String {
    let log = root.join("bind.log");
    let text = fs::read_to_string(&log).unwrap_or_default();
    let _ = fs::remove_file(log);
    text
}

fn built() -> tempfile::TempDir {
    let root = fixture();
    let built = dot_zsh(root.path(), &[], &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    root
}

#[test]
fn the_first_binding_runs_as_the_code_the_build_recorded() {
    let root = built();
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(bundle.contains("_dot_zsh_bound() {"), "{bundle}");
    assert!(
        bundle.contains("_zsh_autosuggest_orig_backward-char() {\n\tzle .backward-char\n}"),
        "{bundle}"
    );
    assert!(!bundle.contains(": __dz_autosuggest"), "{bundle}");
    assert!(bound(root.path()).contains("bundle"));

    let verified = dot_zsh(root.path(), &["verify"], &[]);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
    assert!(verified.stderr.is_empty(), "{}", verified.stderr);
    let log = bound(root.path());
    assert!(log.contains('1'), "{log}");
    assert!(!log.contains("bundle"), "{log}");
}

#[test]
fn other_widgets_than_recorded_are_bound_by_the_plugin() {
    let root = built();
    bound(root.path());
    let verified = dot_zsh(root.path(), &["verify"], &[("EXTRA_WIDGET", "1")]);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
    assert!(bound(root.path()).contains("bundle"));
}

#[test]
fn the_recorded_binding_is_kept_between_builds() {
    let root = built();
    bound(root.path());
    let again = dot_zsh(root.path(), &[], &[]);
    assert!(again.stdout.contains("current"), "{again:?}");
    let dry = dot_zsh(root.path(), &["--dry-run"], &[]);
    assert!(dry.stdout.contains("current"), "{dry:?}");
    assert_eq!(bound(root.path()), "");
}

#[test]
fn a_kept_binding_needs_no_scratch_directory() {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture();
    let scratch = root.path().join("tmp");
    fs::create_dir(&scratch).unwrap();
    let tmp = [("TMPDIR", scratch.to_str().unwrap())];
    let closed = |closed: bool| {
        let mode = if closed { 0o555 } else { 0o755 };
        fs::set_permissions(&scratch, fs::Permissions::from_mode(mode)).unwrap();
    };
    let record = root.path().join(".cache/build/inputs.json");

    closed(true);
    let unbound = dot_zsh(root.path(), &[], &tmp);
    closed(false);
    assert!(unbound.stderr.contains("scratch directory"), "{unbound:?}");
    assert!(!record.exists());
    let built = dot_zsh(root.path(), &[], &tmp);
    assert!(
        built.stdout.contains("  updated  ") && built.stderr.is_empty(),
        "{built:?}"
    );
    dot_zsh(root.path(), &[], &tmp);
    assert!(record.is_file());

    closed(true);
    let kept = dot_zsh(root.path(), &[], &tmp);
    fs::remove_file(&record).unwrap();
    let read = dot_zsh(root.path(), &[], &tmp);
    closed(false);
    assert!(
        kept.stdout.contains("  current  ") && kept.stderr.is_empty(),
        "{kept:?}"
    );
    assert_eq!((read.stdout, read.stderr), (kept.stdout, kept.stderr));
}

#[test]
fn variables_passed_to_verify_do_not_reach_the_recording_shell() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap().replace(
        "zsh_plugin_sources=",
        "[[ -n $VERIFY_WIDGET ]] && zle -N verify-widget extra_widget\nzsh_plugin_sources=",
    );
    fs::write(&rc, text).unwrap();
    let config = root.path().join("config.toml");
    let text = fs::read_to_string(&config).unwrap() + "\n[verify]\nenv = [\"VERIFY_*\"]\n";
    fs::write(&config, text).unwrap();
    let passed = [("VERIFY_WIDGET", "1")];
    let built = dot_zsh(root.path(), &[], &passed);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(bundle.contains("_dot_zsh_bound() {"), "{bundle}");
    assert!(
        !bundle.contains("_zsh_autosuggest_bound_1_verify-widget"),
        "{bundle}"
    );
    let verified = dot_zsh(root.path(), &["verify"], &passed);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
}

#[test]
fn a_dry_run_records_in_scratch_and_writes_nothing() {
    let root = fixture();
    let dry = dot_zsh(root.path(), &["--dry-run"], &[]);
    assert!(dry.success() && dry.stderr.is_empty(), "{dry:?}");
    assert!(dry.stdout.contains("would update"), "{dry:?}");
    assert!(bound(root.path()).contains("bundle"));
    for written in ["zshrc.zsh", "zshrc.zsh.zwc", "commands.json"] {
        assert!(!root.path().join(".cache/build").join(written).exists());
    }
}

fn modified(path: &Path) -> std::time::SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn recording_the_binding_again_leaves_an_unchanged_bundle_alone() {
    let root = built();
    bound(root.path());
    let bundle = root.path().join(".cache/build/zshrc.zsh");
    let wordcode = root.path().join(".cache/build/zshrc.zsh.zwc");
    let text = fs::read_to_string(&bundle).unwrap();
    let times = (modified(&bundle), modified(&wordcode));
    fs::remove_file(root.path().join(".cache/build/commands.json")).unwrap();

    let again = dot_zsh(root.path(), &[], &[]);
    assert!(again.success() && again.stderr.is_empty(), "{again:?}");
    assert!(again.stdout.contains("  current  "), "{again:?}");
    assert!(bound(root.path()).contains("bundle"));
    assert_eq!(fs::read_to_string(&bundle).unwrap(), text);
    assert_eq!((modified(&bundle), modified(&wordcode)), times);
}

#[test]
fn a_dry_run_reports_a_recorded_binding_the_build_left_to_the_plugin() {
    let root = fixture();
    let plugin = root.path().join("zsh/autosuggest.zsh");
    let text = fs::read_to_string(&plugin).unwrap().replace(
        "  local widget\n",
        "  local widget\n  typeset -g bound_once=1\n",
    );
    fs::write(&plugin, text).unwrap();
    let note = "dot-zsh: zsh-autosuggestions: binding sets bound_once; widgets bound at runtime\n";
    let built = dot_zsh(root.path(), &[], &[]);
    assert!(built.success(), "{built:?}");
    assert_eq!(built.stderr, note);
    let dry = dot_zsh(root.path(), &["--dry-run"], &[]);
    assert!(dry.stdout.contains("  current  "), "{dry:?}");
    assert_eq!(dry.stderr, note);
}

const WEZTERM: [(&str, &str); 4] = [
    ("TERM", "xterm-256color"),
    ("COLORTERM", "truecolor"),
    ("TERM_PROGRAM", "WezTerm"),
    ("TERM_PROGRAM_VERSION", "20240203-110809-5046fc22"),
];

const ITERM: [(&str, &str); 6] = [
    ("TERM", "xterm-256color"),
    ("COLORTERM", "truecolor"),
    ("TERM_PROGRAM", "iTerm.app"),
    ("TERM_PROGRAM_VERSION", "3.5.11"),
    ("LC_TERMINAL", "iTerm2"),
    ("LC_TERMINAL_VERSION", "3.5.11"),
];

const APPLE_TERMINAL: [(&str, &str); 3] = [
    ("TERM", "xterm-256color"),
    ("TERM_PROGRAM", "Apple_Terminal"),
    ("TERM_PROGRAM_VERSION", "455.1"),
];

#[test]
fn a_bundle_built_in_one_terminal_is_current_in_another() {
    let root = fixture();
    let built = dot_zsh(root.path(), &[], &WEZTERM);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(bound(root.path()).contains("bundle"));

    let again = dot_zsh(root.path(), &[], &ITERM);
    assert!(again.stdout.contains("  current  "), "{again:?}");
    assert_eq!(bound(root.path()), "");
    let verified = dot_zsh(root.path(), &["verify"], &ITERM);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
    assert!(verified.stderr.is_empty(), "{verified:?}");

    let verified = dot_zsh(root.path(), &["verify"], &APPLE_TERMINAL);
    assert_eq!(verified.stdout, "bundle matches sources\n", "{verified:?}");
    assert!(verified.stderr.is_empty(), "{verified:?}");
    let dry = dot_zsh(root.path(), &["--dry-run"], &APPLE_TERMINAL);
    assert!(dry.stdout.contains("  current  "), "{dry:?}");
}
