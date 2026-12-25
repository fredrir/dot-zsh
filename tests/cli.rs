#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]

mod support;

use std::fs;
use std::path::Path;

use support::{Bin, Ran, executable, tree_pairs};

const RC: &str = "source $CONF/part.zsh\ngreet() { print -r -- hello }\n";

const HELPERS: &str = include_str!("../assets/helpers.zsh");

const SHIPPED_RC: &str = "# dot-zsh: omit
if [[ -z $DOT_ZSH_SKIP && -r ~/.cache/dot-zsh/zshrc.zsh ]]; then
  source ~/.cache/dot-zsh/zshrc.zsh
  return
fi
source ~/.local/share/dot-zsh/helpers.zsh
add_path ~/bin ~/missing
has_cmd tool && cached_eval tool-init tool init
";

const TOOL: &str = "#!/bin/sh\nprintf 'tool_fn() { print -r -- tool }\\n'\n";

fn dot_zsh(home: &Path) -> Bin {
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .home(home)
        .env("PATH", "/usr/bin:/bin")
}

fn zero_config(home: &Path) -> Ran {
    dot_zsh(home).env("ZDOTDIR", home.join("zdot")).run()
}

fn bundle(home: &Path) -> String {
    fs::read_to_string(home.join(".cache/dot-zsh/zshrc.zsh")).unwrap()
}

#[test]
fn the_zsh_completions_are_printed() {
    let ran = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .args(["--completions", "zsh"])
        .run();
    assert!(ran.success(), "{}", ran.stderr);
    assert!(ran.stdout.contains("#compdef dot-zsh"), "{}", ran.stdout);
}

#[test]
fn a_missing_config_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    let ran = dot_zsh(root.path())
        .arg("--config")
        .arg(root.path().join("missing.toml"))
        .run();
    assert!(!ran.success());
    assert!(ran.stderr.contains("missing.toml"), "{}", ran.stderr);
}

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn io_errors_name_the_file_then_the_action() {
    let home = tree_pairs(&[
        (
            ".config/dot-zsh/config.toml",
            "[[target]]\nsource = \"~/rc.zsh\"\n",
        ),
        ("rc.zsh", "source $HOME/part.zsh\n"),
        ("part.zsh", "part=1\n"),
        ("entry.zsh", "entry=1\n"),
    ]);
    let missing = home.path().join("missing.toml");
    let ran = dot_zsh(home.path()).arg("--config").arg(&missing).run();
    assert_eq!(
        ran.stderr,
        format!(
            "dot-zsh: {}: read: No such file or directory (os error 2)\n",
            missing.display()
        )
    );

    let part = home.path().join("part.zsh");
    set_mode(&part, 0o000);
    let built = dot_zsh(home.path()).run();
    assert!(built.success(), "{built:?}");
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {}: read: Permission denied (os error 13); left to runtime\n\
             dot-zsh: {}:1: source: file unreadable; nothing known after it\n",
            part.display(),
            home.path().join("rc.zsh").display()
        )
    );

    let config = home.path().join(".config/dot-zsh/config.toml");
    let entry = home.path().join("entry.zsh");
    set_mode(&entry, 0o000);
    fs::write(&config, "[[target]]\nsource = \"~/entry.zsh\"\n").unwrap();
    let failed = dot_zsh(home.path()).run();
    assert_eq!(
        failed.stderr,
        format!(
            "dot-zsh: {}: read: Permission denied (os error 13)\n",
            entry.display()
        )
    );

    fs::write(&config, "[[target]]\nsource = \"~/rc.zsh\"\n").unwrap();
    fs::write(home.path().join("rc.zsh"), "changed=1\n").unwrap();
    let output = home.path().join(".cache/dot-zsh");
    let unwritable = || {
        set_mode(&output, 0o500);
        let ran = dot_zsh(home.path()).run();
        set_mode(&output, 0o700);
        ran
    };
    let wordcode = output.join("zshrc.zsh.zwc");
    assert_eq!(
        unwritable().stderr,
        format!(
            "dot-zsh: {}: remove: Permission denied (os error 13)\n",
            wordcode.display()
        )
    );
    fs::remove_file(&wordcode).unwrap();
    assert_eq!(
        unwritable().stderr,
        format!(
            "dot-zsh: {}: write: Permission denied (os error 13)\n",
            output.join("zshrc.zsh").display()
        )
    );
}

#[test]
fn every_line_of_a_multi_line_error_is_prefixed() {
    let root = tree_pairs(&[("config.toml", "[[target]\nsource = \"rc.zsh\"\n")]);
    let config = root.path().join("config.toml");
    let ran = dot_zsh(root.path()).arg("--config").arg(&config).run();
    assert_eq!(ran.code(), Some(1), "{ran:?}");
    let lines: Vec<&str> = ran.stderr.lines().collect();
    assert!(lines.len() > 1, "{ran:?}");
    assert!(
        lines[0].starts_with(&format!("dot-zsh: {}: ", config.display())),
        "{ran:?}"
    );
    assert!(
        lines.iter().all(|line| line.starts_with("dot-zsh: ")),
        "{ran:?}"
    );
}

#[test]
fn without_a_config_the_zshrc_zsh_reads_is_built_into_the_cache() {
    let home = tree_pairs(&[
        ("zdot/.zshrc", RC),
        ("zdot/.zshenv", "export CONF=$HOME/conf\n"),
        ("conf/part.zsh", "part=zdotdir\n"),
    ]);
    let built = zero_config(home.path());
    assert!(built.success(), "{built:?}");
    let path = home.path().join(".cache/dot-zsh/zshrc.zsh");
    assert!(
        built
            .stdout
            .starts_with(&format!("zshrc  {}  updated  1 inlined", path.display())),
        "{built:?}"
    );
    let text = bundle(home.path());
    let source = home.path().join("zdot/.zshrc");
    assert!(
        text.contains(&format!("generated from {}\n", source.display())),
        "{text}"
    );
    assert!(text.contains("part=zdotdir"), "{text}");
    let again = zero_config(home.path());
    assert!(again.stdout.contains("  current  "), "{again:?}");
}

#[test]
fn a_glob_over_the_helpers_directory_names_the_helpers_file_from_the_first_build() {
    let home = tree_pairs(&[
        (
            "zdot/.zshrc",
            "for file in ~/.local/share/dot-zsh/*.zsh; do\n  source $file\ndone\n",
        ),
        (".local/share/dot-zsh/extra.zsh", "extra=1\n"),
    ]);
    let first = zero_config(home.path());
    assert!(first.success() && first.stderr.is_empty(), "{first:?}");
    let text = bundle(home.path());
    assert!(
        text.contains("\nextra=1\n") && text.contains("\nadd_path() {"),
        "{text}"
    );
    let again = zero_config(home.path());
    assert!(again.stdout.contains("  current  "), "{again:?}");
    assert_eq!(bundle(home.path()), text);
}

#[test]
fn plugins_found_on_the_plugin_path_are_built_in_without_oh_my_zsh() {
    let home = tree_pairs(&[
        (
            "zdot/.zshrc",
            "source ~/.local/share/dot-zsh/helpers.zsh\nadd_plugin_path ~/plugins\nadd_plugins true:foo\nfor file in $zsh_plugin_sources; do\n  source $file\ndone\n",
        ),
        ("plugins/foo/foo.zsh", "foo_loaded=1\n"),
    ]);
    let built = zero_config(home.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let text = bundle(home.path());
    assert!(text.contains("\nfoo_loaded=1\n"), "{text}");
    assert!(!text.contains("add_plugins true:foo"), "{text}");
}

#[test]
fn removing_a_guard_leaves_an_unchanged_bundle_alone() {
    let home = tree_pairs(&[
        ("zdot/.zshrc", RC),
        ("zdot/.zshenv", "export CONF=$HOME/conf\n"),
        ("conf/part.zsh", "part=zdotdir\n"),
    ]);
    assert!(zero_config(home.path()).success());
    let output = home.path().join(".cache/dot-zsh");
    let modified = |name: &str| fs::metadata(output.join(name)).unwrap().modified().unwrap();
    let times = (modified("zshrc.zsh"), modified("zshrc.zsh.zwc"));
    let guard = output.join("zshrc.rcs.zsh");
    fs::write(&guard, "setopt no_global_rcs\n").unwrap();

    let dry = dot_zsh(home.path())
        .env("ZDOTDIR", home.path().join("zdot"))
        .arg("--dry-run")
        .run();
    assert!(dry.stdout.contains("  would update  "), "{dry:?}");
    let built = zero_config(home.path());
    assert!(built.stdout.contains("  updated  "), "{built:?}");
    assert!(!guard.exists());
    assert_eq!((modified("zshrc.zsh"), modified("zshrc.zsh.zwc")), times);
}

#[test]
fn the_zshenv_in_home_comes_before_the_one_in_zdotdir() {
    let home = tree_pairs(&[
        ("zdot/.zshrc", RC),
        ("zdot/.zshenv", "export CONF=$HOME/conf\n"),
        (".zshenv", "export CONF=$HOME/home\n"),
        ("conf/part.zsh", "part=zdotdir\n"),
        ("home/part.zsh", "part=home\n"),
    ]);
    let built = zero_config(home.path());
    assert!(built.success(), "{built:?}");
    let text = bundle(home.path());
    assert!(text.contains("part=home"), "{text}");
}

#[test]
fn a_zdotdir_the_zshenv_sets_without_exporting_it_is_followed() {
    for (assignment, dir) in [
        ("ZDOTDIR=$HOME/zdot", "zdot"),
        (
            "ZDOTDIR=${XDG_CONFIG_HOME:-$HOME/.config}/zsh",
            ".config/zsh",
        ),
    ] {
        let zshenv = format!("{assignment}\nexport CONF=$HOME/conf\n");
        let home = tree_pairs(&[
            (".zshenv", zshenv.as_str()),
            (&format!("{dir}/.zshrc"), RC),
            ("conf/part.zsh", "part=zdotdir\n"),
        ]);
        let built = dot_zsh(home.path()).env_remove("ZDOTDIR").run();
        assert!(built.success() && built.stderr.is_empty(), "{built:?}");
        let text = bundle(home.path());
        let source = home.path().join(dir).join(".zshrc");
        assert!(
            text.contains(&format!("generated from {}\n", source.display())),
            "{text}"
        );
        assert!(text.contains("part=zdotdir"), "{text}");
        let located = dot_zsh(home.path())
            .env_remove("ZDOTDIR")
            .args(["where", "greet"])
            .run();
        assert_eq!(located.stdout, format!("greet  {}:2\n", source.display()));
    }
}

#[test]
fn the_config_is_found_in_xdg_config_home_then_in_home() {
    let config = "output = \"out\"\n\n[[target]]\nsource = \"~/rc.zsh\"\n";
    let home = tree_pairs(&[
        ("rc.zsh", "greet() { print -r -- hello }\n"),
        ("xdg/dot-zsh/config.toml", config),
        (".config/dot-zsh/config.toml", config),
    ]);
    let xdg = home.path().join("xdg");
    let built = dot_zsh(home.path()).env("XDG_CONFIG_HOME", &xdg).run();
    assert!(built.success(), "{built:?}");
    assert!(xdg.join("dot-zsh/out/zshrc.zsh").is_file());
    assert!(!home.path().join(".config/dot-zsh/out").exists());
    let built = dot_zsh(home.path()).env_remove("XDG_CONFIG_HOME").run();
    assert!(built.success(), "{built:?}");
    assert!(home.path().join(".config/dot-zsh/out/zshrc.zsh").is_file());
}

#[test]
fn where_reads_the_config_the_build_found() {
    let home = tree_pairs(&[
        ("rc.zsh", "greet() { print -r -- hello }\n"),
        (
            ".config/dot-zsh/config.toml",
            "[[target]]\nsource = \"~/rc.zsh\"\n",
        ),
    ]);
    let built = dot_zsh(home.path()).run();
    assert!(built.success(), "{built:?}");
    let ran = dot_zsh(home.path()).args(["where", "greet"]).run();
    assert!(ran.success(), "{ran:?}");
    let rc = home.path().join("rc.zsh");
    assert_eq!(ran.stdout, format!("greet  {}:1\n", rc.display()));
}

fn startup(home: &Path, report: &str, sources: bool) -> Ran {
    let script = format!("[[ -r ~/.zshenv ]] && source ~/.zshenv; source ~/.zshrc; {report}");
    let command = Bin::new("zsh")
        .args(["-fc", &script])
        .home(home)
        .env("PATH", "/usr/bin:/bin");
    match sources {
        true => command.env("DOT_ZSH_SKIP", "1").run(),
        false => command.run(),
    }
}

fn shipped_home() -> tempfile::TempDir {
    let home = tree_pairs(&[
        (".zshrc", SHIPPED_RC),
        (".zshenv", "export XDG_CACHE_HOME=$HOME/.cache\n"),
        ("bin/", ""),
    ]);
    executable(&home.path().join("bin/tool"), TOOL);
    home
}

#[test]
fn the_shipped_helpers_are_compiled_whether_or_not_their_file_exists() {
    let home = shipped_home();
    let helpers = home.path().join(".local/share/dot-zsh/helpers.zsh");
    let dry = dot_zsh(home.path()).arg("--dry-run").run();
    assert!(dry.success() && dry.stderr.is_empty(), "{dry:?}");
    assert!(dry.stdout.contains("  would update  "), "{dry:?}");
    assert!(!helpers.exists());

    let built = dot_zsh(home.path()).run();
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert_eq!(fs::read_to_string(&helpers).unwrap(), HELPERS);
    let text = bundle(home.path());
    let bin = home.path().join("bin");
    assert!(
        text.contains(&format!("path=({} \"${{path[@]}}\")", bin.display())),
        "{text}"
    );
    assert!(!text.contains("add_path ~/bin"), "{text}");
    assert!(!text.contains("cached_eval tool-init"), "{text}");

    fs::remove_file(&helpers).unwrap();
    let dry = dot_zsh(home.path()).arg("--dry-run").run();
    assert!(dry.stdout.contains("  current  "), "{dry:?}");
    assert!(!helpers.exists());
    fs::write(&helpers, "defer() { :; }\n").unwrap();
    let again = dot_zsh(home.path()).run();
    assert!(again.stdout.contains("  current  "), "{again:?}");
    assert_eq!(bundle(home.path()), text);
    assert_eq!(fs::read_to_string(&helpers).unwrap(), HELPERS);
}

#[test]
fn the_shipped_helpers_run_like_the_bundle_and_cache_eval_output_by_name() {
    let home = shipped_home();
    assert!(dot_zsh(home.path()).run().success());
    let report = "print -r -- $path[1] $(tool_fn)";
    let run = |sources: bool| startup(home.path(), report, sources);
    let bundle = run(false);
    assert!(bundle.success() && bundle.stderr.is_empty(), "{bundle:?}");
    let cache = home.path().join(".cache/dot-zsh/eval/tool-init.zsh");
    assert!(!cache.exists());
    let sources = run(true);
    assert!(
        sources.success() && sources.stderr.is_empty(),
        "{sources:?}"
    );
    assert_eq!(bundle.stdout, sources.stdout);
    let bin = home.path().join("bin");
    assert_eq!(sources.stdout, format!("{} tool\n", bin.display()));
    assert!(cache.is_file());

    let located = dot_zsh(home.path()).args(["where", "tool_fn"]).run();
    assert_eq!(located.stdout, format!("tool_fn  {}:1\n", cache.display()));
}

#[test]
fn add_fpath_keeps_the_build_time_fpath_current() {
    let rc = SHIPPED_RC.replace(
        "add_path ~/bin ~/missing\nhas_cmd tool && cached_eval tool-init tool init\n",
        "fpath=(~/a)\nadd_fpath ~/b ~/missing\nfor dir in $fpath; do\n  source $dir/init.zsh\ndone\n",
    );
    let home = tree_pairs(&[
        (".zshrc", rc.as_str()),
        ("a/init.zsh", "order+=(a)\n"),
        ("b/init.zsh", "order+=(b)\n"),
    ]);
    let built = dot_zsh(home.path()).run();
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let text = bundle(home.path());
    let unrolled = format!("dir={}\n", home.path().join("b").display());
    assert!(text.contains(&unrolled), "{text}");
    let report = "print -r -- $order";
    let sources = startup(home.path(), report, true);
    assert_eq!(sources.stdout, "b a\n", "{sources:?}");
    assert_eq!(startup(home.path(), report, false).stdout, sources.stdout);

    let zshrc = home.path().join(".zshrc");
    let text = fs::read_to_string(&zshrc).unwrap();
    let unknown = text.replace("add_fpath ~/b ~/missing", "add_fpath $(print -r -- ~/b)");
    fs::write(&zshrc, unknown).unwrap();
    assert!(dot_zsh(home.path()).run().success());
    assert!(bundle(home.path()).contains("for dir in $fpath"));
    assert_eq!(startup(home.path(), report, false).stdout, "b a\n");
}

const CACHED: &str = "#!/bin/sh\ncase $1 in\n  ok) printf 'ok_fn() { print -r -- ok }\\nprint -r -- \"seen=${cache-unset},${bin-unset},$#,$1\"\\n' ;;\n  fail) printf 'partial_fn() { :; }\\n'; exit 1 ;;\nesac\n";

#[test]
fn cached_eval_caches_only_complete_output_and_hides_its_locals() {
    let home = tree_pairs(&[("helpers.zsh", HELPERS), ("bin/", "")]);
    executable(&home.path().join("bin/tool"), CACHED);
    let script = "setopt no_clobber; source ~/helpers.zsh\n\
        cached_eval ok tool ok; print -r -- ok=$? $(ok_fn)\n\
        touch -t 203001010000 ~/bin/tool; cached_eval ok tool ok; print -r -- again=$?\n\
        cached_eval bad tool fail; print -r -- bad=$? ${+functions[partial_fn]}\n\
        cached_eval gone absent-tool; print -r -- gone=$?\n\
        print -r -- ~/.cache/dot-zsh/eval/*(N:t) empty ~/.cache/dot-zsh/eval/*(NL0:t)";
    let bin = home.path().join("bin");
    let ran = Bin::new("zsh")
        .args(["-fc", script])
        .home(home.path())
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .run();
    assert!(ran.success() && ran.stderr.is_empty(), "{ran:?}");
    assert_eq!(
        ran.stdout,
        "seen=unset,unset,2,tool\nok=0 ok\nseen=unset,unset,2,tool\nagain=0\nbad=0 0\ngone=0\nbad.zsh ok.zsh empty bad.zsh\n"
    );
}

const SPY: &str =
    "#!/bin/sh\necho \"${0##*/}\" >> \"$SPY_LOG\"\nPATH=/usr/bin:/bin exec \"${0##*/}\" \"$@\"\n";

const RECORDED: &str = "#!/bin/sh\necho \"$1\" >> \"$SPY_LOG\"\ncase $1 in\n  ok) printf 'ok_fn() { print -r -- ok }\\n' ;;\n  fail) printf 'partial_fn() { :; }\\n'; exit 3 ;;\n  term) printf 'partial_fn() { :; }\\n'; kill -TERM $$ ;;\nesac\n";

#[test]
fn cached_eval_keeps_a_failure_until_the_command_is_newer_and_starts_no_process_it_can_do_without()
{
    let home = tree_pairs(&[("helpers.zsh", HELPERS), ("bin/", ""), ("spy/", "")]);
    executable(&home.path().join("bin/tool"), RECORDED);
    for name in ["mkdir", "mv", "rm"] {
        executable(&home.path().join("spy").join(name), SPY);
    }
    let script = "source ~/helpers.zsh\n\
        cached_eval dir ~/bin; print -r -- dir=$?\n\
        cached_eval ok tool ok; cached_eval again tool ok\n\
        cached_eval ok tool ok; print -r -- ok=$? $(ok_fn)\n\
        cached_eval bad tool fail; cached_eval bad tool fail; print -r -- bad=$?\n\
        cached_eval term tool term; cached_eval term tool term; print -r -- term=$?\n\
        print -r -- partial=${+functions[partial_fn]}\n\
        touch -t 203001010000 ~/bin/tool; cached_eval bad tool fail\n\
        print -r -- ~/.cache/dot-zsh/eval/*(N:t) empty ~/.cache/dot-zsh/eval/*(NL0:t)";
    let (bin, spy) = (home.path().join("bin"), home.path().join("spy"));
    let log = home.path().join("spy.log");
    let ran = Bin::new("zsh")
        .args(["-fc", script])
        .home(home.path())
        .env(
            "PATH",
            format!("{}:{}:/usr/bin:/bin", spy.display(), bin.display()),
        )
        .env("SPY_LOG", &log)
        .run();
    assert!(ran.success() && ran.stderr.is_empty(), "{ran:?}");
    assert_eq!(
        ran.stdout,
        "dir=0\nok=0 ok\nbad=0\nterm=0\npartial=0\nagain.zsh bad.zsh ok.zsh empty bad.zsh\n"
    );
    assert_eq!(
        fs::read_to_string(log).unwrap(),
        "mkdir\nok\nmv\nok\nmv\nfail\nmv\nterm\nrm\nterm\nrm\nfail\nmv\n"
    );
}

#[test]
fn cached_eval_of_a_name_that_is_no_command_caches_nothing_where_a_file_has_that_name() {
    let home = tree_pairs(&[("helpers.zsh", HELPERS), ("project/", "")]);
    executable(&home.path().join("project/tool"), CACHED);
    let script = "source ~/helpers.zsh\n\
        cached_eval init tool ok; print -r -- init=$? cached ~/.cache/dot-zsh/eval/*(N:t)";
    let ran = Bin::new("zsh")
        .args(["-fc", script])
        .current_dir(home.path().join("project"))
        .home(home.path())
        .env("PATH", "/usr/bin:/bin")
        .run();
    assert!(ran.success() && ran.stderr.is_empty(), "{ran:?}");
    assert_eq!(ran.stdout, "init=0 cached\n");
}

const LATIN1: &str = "#!/bin/sh\nprintf 'tool_fn() { print -r -- tool } # caf\\351\\n'\n";

#[test]
fn cached_eval_output_the_build_cannot_hold_runs_like_the_sources() {
    let home = shipped_home();
    executable(&home.path().join("bin/tool"), LATIN1);
    assert!(dot_zsh(home.path()).run().success());
    let report = "print -r -- $(tool_fn)";
    let sources = startup(home.path(), report, true);
    assert_eq!(sources.stdout, "tool\n", "{sources:?}");
    let bundle = startup(home.path(), report, false);
    assert_eq!(bundle.stdout, sources.stdout, "{bundle:?}");
}

#[test]
fn cached_eval_output_the_build_cannot_hold_leaves_the_call_with_a_note() {
    let home = shipped_home();
    executable(&home.path().join("bin/tool"), LATIN1);
    let built = dot_zsh(home.path()).run();
    assert!(built.success(), "{built:?}");
    let note = "cached_eval tool init: output not UTF-8; left to run";
    assert!(built.stderr.contains(note), "{built:?}");
    let bundle = fs::read_to_string(home.path().join(".cache/dot-zsh/zshrc.zsh")).unwrap();
    assert!(
        bundle.contains("cached_eval tool-init tool init"),
        "{bundle}"
    );

    let large = "#!/bin/sh\nprintf 'big_fn() { : }\\n: '\nhead -c 1048576 /dev/zero | tr '\\0' x\n";
    executable(&home.path().join("bin/tool"), large);
    let built = dot_zsh(home.path()).run();
    let note = "cached_eval tool init: output too large; left to run";
    assert!(built.success() && built.stderr.contains(note), "{built:?}");
    let report = "print -r -- $+functions[big_fn]";
    let sources = startup(home.path(), report, true);
    assert_eq!(sources.stdout, "1\n", "{sources:?}");
    assert_eq!(startup(home.path(), report, false).stdout, sources.stdout);
}

#[test]
fn cached_eval_of_a_command_a_function_shadows_runs_like_the_sources() {
    let rc = SHIPPED_RC.replace(
        "has_cmd tool &&",
        "tool() { print -r -- 'tool_fn() { print -r -- wrapped }' }\nhas_cmd tool &&",
    );
    let home = tree_pairs(&[
        (".zshrc", rc.as_str()),
        (".zshenv", "export XDG_CACHE_HOME=$HOME/.cache\n"),
        ("bin/", ""),
    ]);
    executable(&home.path().join("bin/tool"), TOOL);
    assert!(dot_zsh(home.path()).run().success());
    let report = "print -r -- $(tool_fn)";
    let sources = startup(home.path(), report, true);
    assert_eq!(sources.stdout, "wrapped\n", "{sources:?}");
    let bundle = startup(home.path(), report, false);
    assert_eq!(bundle.stdout, sources.stdout, "{bundle:?}");
}

const PORTABLE_RC: &str = "# dot-zsh: omit
if [[ -z $DOT_ZSH_SKIP && -r ${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/zshrc.zsh ]]; then
  source ${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/zshrc.zsh
  return
fi
[[ -r ${XDG_DATA_HOME:-$HOME/.local/share}/dot-zsh/helpers.zsh ]] &&
  source ${XDG_DATA_HOME:-$HOME/.local/share}/dot-zsh/helpers.zsh
add_path ~/bin ~/missing
has_cmd tool && cached_eval tool-init tool init
";

#[test]
fn the_portable_helpers_line_compiles_wherever_the_xdg_directories_are() {
    let home = tree_pairs(&[(".zshrc", PORTABLE_RC), ("bin/", "")]);
    executable(&home.path().join("bin/tool"), TOOL);
    let (data, cache) = (home.path().join("data"), home.path().join("cache"));
    let xdg = |command: Bin| {
        command
            .env("XDG_DATA_HOME", &data)
            .env("XDG_CACHE_HOME", &cache)
    };
    let built = xdg(dot_zsh(home.path())).run();
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let helpers = data.join("dot-zsh/helpers.zsh");
    assert_eq!(fs::read_to_string(&helpers).unwrap(), HELPERS);
    let path = cache.join("dot-zsh/zshrc.zsh");
    let text = fs::read_to_string(&path).unwrap();
    let bin = home.path().join("bin");
    assert!(
        text.contains(&format!("path=({} \"${{path[@]}}\")", bin.display())),
        "{text}"
    );
    assert!(!text.contains("helpers.zsh"), "{text}");
    fs::remove_file(&helpers).unwrap();
    let again = xdg(dot_zsh(home.path())).run();
    assert!(again.stdout.contains("  current  "), "{again:?}");

    let report = "source ~/.zshrc; print -r -- $path[1] $(tool_fn)";
    let run = |sources: bool| {
        let command = xdg(Bin::new("zsh"))
            .args(["-fc", report])
            .env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin");
        match sources {
            true => command.env("DOT_ZSH_SKIP", "1").run(),
            false => command.run(),
        }
    };
    let bundled = run(false);
    assert!(
        bundled.success() && bundled.stderr.is_empty(),
        "{bundled:?}"
    );
    let sources = run(true);
    assert!(
        sources.success() && sources.stderr.is_empty(),
        "{sources:?}"
    );
    assert_eq!(bundled.stdout, format!("{} tool\n", bin.display()));
    assert_eq!(sources.stdout, bundled.stdout);

    let cached = cache.join("dot-zsh/eval/tool-init.zsh");
    let located = xdg(dot_zsh(home.path())).args(["where", "tool_fn"]).run();
    assert_eq!(located.stdout, format!("tool_fn  {}:1\n", cached.display()));
}
