#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

use std::fs;
use std::path::Path;

mod support;

use support::{Bin, Ran, executable, tree_pairs};

const HELPERS: &str = r#"has_cmd() { (($+commands[$1])); }
add_path() {
  local -a valid_paths=()
  local dir
  for dir in "$@"; do
    [[ -d "$dir" ]] && valid_paths+=("$dir")
  done
  path=("${valid_paths[@]}" "${path[@]}")
}
cached_eval() {
  () {
    local cache=$1 bin=$2 output
    shift
    [[ $bin == */* ]] || bin=${commands[$bin]-}
    [[ -f $bin && -x $bin ]] || return
    [[ -f $cache && ! $bin -nt $cache ]] && return
    output=$("$@" 2>/dev/null </dev/null) || return
    [[ -d ${cache:h} ]] || command mkdir -p -- "${cache:h}" || return
    print -r -- "$output" >|"$cache.$$" && command mv -f -- "$cache.$$" "$cache"
  } "${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/eval/$1.zsh" "${@:2}" || return 0
  source "${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/eval/$1.zsh" "${@:2}"
}
"#;

const PROBE: &str = "#!/bin/sh\necho probe >> \"$PROBE_LOG\"\nprintf 'folded value\\n'\n";

const TOOL: &str = "#!/bin/sh\necho tool >> \"$PROBE_LOG\"\nprintf 'local hidden=1\\ntool_completion() { print -r -- completed }\\ntool_zero=$0\\n'\n";

const REPORT: &str = r#"print -r -- "early=$early late=${late-unset} self=$self dir=$selfdir prompt=$prompt_file folded=$folded fn=$(tool_completion) hidden=${hidden-unset} zero=$tool_zero has=${has_probe-no} first=$path[1] f=$(f_zero) loop=$part""#;

fn fixture() -> tempfile::TempDir {
    let root = tree_pairs(&[
        (
            "config.toml",
            "output = \".cache/build\"\nambient = [\"HOME\", \"PROBE_LOG\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\nenv = [\"zsh/env.zsh\"]\n\n[fold]\ncommands = [\"probe --value\", \"absent --value\"]\n",
        ),
        (
            "zsh/env.zsh",
            "export CONF=\"$HOME/zsh\"\nexport XDG_CACHE_HOME=\"$HOME/.cache\"\n",
        ),
        (
            "zsh/rc.zsh",
            "# dot-zsh: omit\nif [[ -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.zsh ]]; then\n  source $HOME/.cache/build/zshrc.zsh\n  return\nfi\nsource \"$CONF/utils.zsh\"\nadd_path \"$HOME/bin\" \"$HOME/missing\"\nfor part in \"$CONF\"/parts/*.zsh(N); do\n  source \"$part\"\ndone\n",
        ),
        ("zsh/utils.zsh", HELPERS),
        (
            "zsh/parts/10-return.zsh",
            "early=1\n[[ -n $STOP ]] && return 0\nlate=1\n",
        ),
        (
            "zsh/parts/20-zero.zsh",
            "self=$0\nselfdir=${0:A:h}\nprompt_file=${(%):-%x}\nf_zero() { print -r -- $0 }\n",
        ),
        (
            "zsh/parts/30-fold.zsh",
            "folded=\"$(probe --value)\"\nhas_cmd probe && has_probe=yes\nhas_cmd absent && absent=\"$(absent --value)\"\n",
        ),
        (
            "zsh/parts/40-cached.zsh",
            "cached_eval tool-completion tool --completions zsh\n",
        ),
    ]);
    fs::create_dir_all(root.path().join("bin")).unwrap();
    executable(&root.path().join("bin/probe"), PROBE);
    executable(&root.path().join("bin/tool"), TOOL);
    root
}

fn path(root: &Path) -> String {
    format!("{}:/usr/bin:/bin", root.join("bin").display())
}

fn build(root: &Path, args: &[&str]) -> Ran {
    build_on(root, &path(root), args)
}

fn build_on(root: &Path, path: &str, args: &[&str]) -> Ran {
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .args(args)
        .home(root)
        .env("PATH", path)
        .env("PROBE_LOG", root.join("build.log"))
        .run()
}

// a search path with the fixture's programs, zsh and `locale`, and nothing else a system may
// have installed, as `atuin` is in `/usr/bin` on some
fn bare_path(root: &Path) -> String {
    let system = root.join("system");
    fs::create_dir_all(&system).unwrap();
    let dirs: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
    for name in ["zsh", "locale"] {
        let found = dirs
            .iter()
            .map(|dir| dir.join(name))
            .find(|file| file.is_file());
        std::os::unix::fs::symlink(found.unwrap(), system.join(name)).unwrap();
    }
    format!("{}:{}", root.join("bin").display(), system.display())
}

fn startup(root: &Path, bundle: bool, extra: &[(&str, &str)]) -> Ran {
    shell(root, bundle, REPORT, extra)
}

fn shell(root: &Path, bundle: bool, script: &str, extra: &[(&str, &str)]) -> Ran {
    let mut command = Bin::new("zsh")
        .args([
            "-fc",
            &format!("source zsh/env.zsh; source zsh/rc.zsh; {script}"),
        ])
        .current_dir(root)
        .home(root)
        .env("PATH", path(root))
        .env("PROBE_LOG", root.join("run.log"));
    if !bundle {
        command = command.env("NO_BUNDLE", "1");
    }
    for (name, value) in extra {
        command = command.env(name, value);
    }
    command.run()
}

fn log(root: &Path) -> String {
    fs::read_to_string(root.join("run.log")).unwrap_or_default()
}

#[test]
fn the_bundle_runs_like_the_sources() {
    let root = fixture();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    assert!(built.stderr.is_empty(), "{}", built.stderr);
    assert!(built.stdout.contains("updated"), "{}", built.stdout);

    let sources = startup(root.path(), false, &[]);
    let bundle = startup(root.path(), true, &[]);
    assert!(
        sources.success() && bundle.success(),
        "{sources:?} {bundle:?}"
    );
    assert_eq!(bundle.stdout, sources.stdout);
    assert!(sources.stdout.contains("late=1"), "{}", sources.stdout);
    assert!(
        sources.stdout.contains("folded=folded value"),
        "{}",
        sources.stdout
    );
    assert!(
        sources.stdout.contains("fn=completed hidden=unset"),
        "{}",
        sources.stdout
    );
    assert!(sources.stdout.contains("f=f_zero"), "{}", sources.stdout);
}

#[test]
fn words_expand_with_the_options_set_before_them() {
    let root = fixture();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap()
        + "setopt sh_word_split\nfiles=\"$CONF/split/a.zsh $CONF/split/b.zsh\"\n\
           for file in $files; do\n  source \"$file\"\ndone\n";
    fs::write(&rc, text).unwrap();
    fs::create_dir_all(root.path().join("zsh/split")).unwrap();
    fs::write(root.path().join("zsh/split/a.zsh"), "split_a=1\n").unwrap();
    fs::write(root.path().join("zsh/split/b.zsh"), "split_b=1\n").unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let report = r#"print -r -- "a=${split_a-unset} b=${split_b-unset}""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    assert_eq!(sources.stdout, "a=1 b=1\n");
    assert_eq!(bundle.stdout, sources.stdout, "{bundle:?}");
}

#[test]
fn a_return_still_leaves_only_its_file() {
    let root = fixture();
    assert!(build(root.path(), &[]).success());
    let sources = startup(root.path(), false, &[("STOP", "1")]);
    let bundle = startup(root.path(), true, &[("STOP", "1")]);
    assert_eq!(bundle.stdout, sources.stdout);
    assert!(
        bundle.stdout.contains("early=1 late=unset"),
        "{}",
        bundle.stdout
    );
    assert!(
        bundle.stdout.contains("folded=folded value"),
        "{}",
        bundle.stdout
    );
}

#[test]
fn an_error_still_stops_only_its_file() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/15-error.zsh"),
        "erred=1\n: $(( 1 / 0 ))\nunreached=1\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let report = r#"print -r -- "erred=$erred unreached=${unreached-unset} folded=$folded fn=$(tool_completion)""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    assert_eq!(bundle.stdout, sources.stdout);
    assert!(
        bundle
            .stdout
            .contains("erred=1 unreached=unset folded=folded value fn=completed"),
        "{}",
        bundle.stdout
    );
}

#[test]
fn the_status_after_a_file_is_what_source_gives() {
    let root = fixture();
    let files = [
        (
            "zsh/inner-error.zsh",
            "inner_zero=${0:t}\n: $(( 1 / 0 ))\ninner_late=1\n",
        ),
        ("zsh/inner-ok.zsh", "inner_ok=1\nfalse\n"),
        (
            "zsh/parts/15-status.zsh",
            "source \"$CONF/inner-error.zsh\"\nerror_status=$?\nouter_zero=${0:t}\nsource \"$CONF/inner-ok.zsh\"\nok_status=$?\n",
        ),
    ];
    for (path, text) in files {
        fs::write(root.path().join(path), text).unwrap();
    }
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains("inner_late=1") && bundle.contains("_dot_zsh_status\n"),
        "{bundle}"
    );
    let report = same(
        root.path(),
        r#"print -r -- "error=$error_status ok=$ok_status zero=$inner_zero,$outer_zero late=${inner_late-unset} stopped=${_dot_zsh_stopped-unset}""#,
    );
    assert_eq!(
        report,
        "error=126 ok=1 zero=inner-error.zsh,15-status.zsh late=unset stopped=unset\n"
    );
}

#[test]
fn folded_commands_do_not_run_at_startup() {
    let root = fixture();
    assert!(build(root.path(), &[]).success());
    startup(root.path(), false, &[]);
    assert_eq!(log(root.path()), "probe\ntool\n");
    fs::remove_file(root.path().join("run.log")).unwrap();
    startup(root.path(), true, &[]);
    assert_eq!(log(root.path()), "");
}

#[test]
fn rebuilding_unchanged_sources_rewrites_nothing() {
    let root = fixture();
    let dry = build(root.path(), &["--dry-run"]);
    assert!(dry.stdout.contains("would update"), "{}", dry.stdout);
    assert!(!root.path().join(".cache/build/zshrc.zsh").exists());
    assert!(build(root.path(), &[]).success());
    let again = build(root.path(), &[]);
    assert!(again.stdout.contains("current"), "{}", again.stdout);
}

#[test]
fn an_unrecognized_helper_is_left_to_run() {
    let root = fixture();
    let utils = root.path().join("zsh/utils.zsh");
    let changed = fs::read_to_string(&utils)
        .unwrap()
        .replace("valid_paths+=(\"$dir\")", "valid_paths+=($dir)");
    fs::write(&utils, changed).unwrap();
    let built = build(root.path(), &[]);
    assert!(
        built.stderr.contains("add_path: unrecognized definition"),
        "{}",
        built.stderr
    );
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(bundle.contains("add_path \"$HOME/bin\""), "{bundle}");
    assert_eq!(
        startup(root.path(), true, &[]).stdout,
        startup(root.path(), false, &[]).stdout
    );
}

fn wordcode_version(path: &Path) -> String {
    let header = fs::read(path).unwrap();
    let version = &header[8..];
    String::from_utf8(version[..version.iter().position(|byte| *byte == 0).unwrap()].to_vec())
        .unwrap()
}

fn shell_version() -> String {
    Bin::new("zsh")
        .args(["-fc", "print -r -- $ZSH_VERSION"])
        .run()
        .stdout
        .trim()
        .to_string()
}

fn modified(path: &Path) -> std::time::SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn the_build_compiles_the_wordcode_the_bundle_uses() {
    let root = fixture();
    let bundle = root.path().join(".cache/build/zshrc.zsh");
    let wordcode = root.path().join(".cache/build/zshrc.zsh.zwc");
    assert!(build(root.path(), &["--dry-run"]).success());
    assert!(!wordcode.exists());
    assert!(build(root.path(), &[]).success());
    assert!(modified(&wordcode) > modified(&bundle));
    assert_eq!(wordcode_version(&wordcode), shell_version());
    let compiled = fs::read(&wordcode).unwrap();
    let staging = root.path().join("prelude.zwc");
    assert!(
        Bin::new("zsh")
            .args(["-fc", "zcompile -U $1 $2", "zsh"])
            .arg(&staging)
            .arg(&bundle)
            .run()
            .success()
    );
    assert_eq!(compiled, fs::read(&staging).unwrap());

    let again = build(root.path(), &[]);
    assert!(again.stdout.contains("current"), "{}", again.stdout);
    fs::remove_file(&wordcode).unwrap();
    let dry = build(root.path(), &["--dry-run"]);
    assert!(dry.stdout.contains("would update"), "{}", dry.stdout);
    assert!(!wordcode.exists());
    let rebuilt = build(root.path(), &[]);
    assert!(rebuilt.stdout.contains("updated"), "{}", rebuilt.stdout);
    assert_eq!(fs::read(&wordcode).unwrap(), compiled);

    startup(root.path(), true, &[]);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(fs::read(&wordcode).unwrap(), compiled);
    assert_eq!(
        startup(root.path(), true, &[]).stdout,
        startup(root.path(), false, &[]).stdout
    );
}

#[test]
fn wordcode_from_another_zsh_version_is_recompiled_by_the_shell() {
    let root = fixture();
    assert!(build(root.path(), &[]).success());
    executable(
        &root.path().join("bin/sync"),
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$HOME/sync.log\"\nexit 1\n",
    );
    let wordcode = root.path().join(".cache/build/zshrc.zsh.zwc");
    let mut header = fs::read(&wordcode).unwrap();
    let version = shell_version().len();
    header[8..8 + version].fill(0);
    header[8..11].copy_from_slice(b"0.0");
    let stale = root.path().join("stale.zwc");
    fs::write(&stale, &header).unwrap();
    fs::rename(&stale, &wordcode).unwrap();
    assert_eq!(wordcode_version(&wordcode), "0.0");

    startup(root.path(), true, &[]);
    for _ in 0..50 {
        if wordcode_version(&wordcode) != "0.0" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(wordcode_version(&wordcode), shell_version());
    let synced = fs::read_to_string(root.path().join("sync.log")).unwrap();
    let staged = root.path().join(".cache/build/zshrc.zsh.");
    assert!(
        synced.starts_with(&*staged.to_string_lossy()) && synced.ends_with(".zwc\n"),
        "{synced}"
    );
    let rebuilt = build(root.path(), &[]);
    assert!(rebuilt.stdout.contains("current"), "{}", rebuilt.stdout);
}

#[test]
fn without_zsh_the_build_warns_and_leaves_the_wordcode_to_the_shell() {
    let root = fixture();
    let built = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.path().join("config.toml"))
        .home(root.path())
        .env("PATH", root.path().join("bin"))
        .env_remove("SHELL")
        .env("PROBE_LOG", root.path().join("build.log"))
        .run();
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("zsh not found; wordcode left to the shell"),
        "{}",
        built.stderr
    );
    assert!(!root.path().join(".cache/build/zshrc.zsh.zwc").exists());
}

#[derive(Debug)]
struct Notes {
    warnings: Vec<String>,
    skipped: Vec<String>,
}

fn notes(root: &Path) -> Notes {
    let built = build(root, &["--dry-run", "--json"]);
    assert!(built.success(), "{built:?}");
    let targets: serde_json::Value = serde_json::from_str(&built.stdout).unwrap();
    let strings = |key: &str| {
        targets[0][key]
            .as_array()
            .unwrap()
            .iter()
            .map(|note| note.as_str().unwrap().to_string())
            .collect()
    };
    Notes {
        warnings: strings("warnings"),
        skipped: strings("skipped"),
    }
}

#[test]
fn only_own_code_warns_when_left_to_run() {
    let root = fixture();
    let outside = tempfile::tempdir().unwrap();
    let unrewritable = "( return 1 )\n";
    fs::write(outside.path().join("vendor.zsh"), unrewritable).unwrap();
    fs::write(root.path().join("zsh/parts/50-own.zsh"), unrewritable).unwrap();
    let rc = format!(
        "source {}\nsource {}\n",
        root.path().join("zsh/parts/50-own.zsh").display(),
        outside.path().join("vendor.zsh").display()
    );
    fs::write(root.path().join("zsh/rc.zsh"), rc).unwrap();

    let built = notes(root.path());
    assert!(
        built
            .warnings
            .iter()
            .any(|note| note.contains("50-own.zsh")),
        "{built:?}"
    );
    assert!(
        built.skipped.iter().any(|note| note.contains("vendor.zsh")),
        "{built:?}"
    );
    assert!(
        !built
            .warnings
            .iter()
            .any(|note| note.contains("vendor.zsh")),
        "{built:?}"
    );
}

#[test]
fn code_in_another_checkout_under_the_source_does_not_warn_when_left_to_run() {
    let root = fixture();
    let vendor = root.path().join("zsh/vendor");
    fs::create_dir_all(vendor.join(".git")).unwrap();
    fs::write(vendor.join("plugin.zsh"), "( return 1 )\n").unwrap();
    let rc = format!("source {}\n", vendor.join("plugin.zsh").display());
    fs::write(root.path().join("zsh/rc.zsh"), rc).unwrap();

    let built = notes(root.path());
    assert!(
        built.skipped.iter().any(|note| note.contains("plugin.zsh")),
        "{built:?}"
    );
    assert!(
        !built
            .warnings
            .iter()
            .any(|note| note.contains("plugin.zsh")),
        "{built:?}"
    );
}

#[test]
fn a_git_file_naming_a_git_directory_marks_a_checkout_of_its_own() {
    let root = fixture();
    fs::create_dir_all(root.path().join(".modules/vendor")).unwrap();
    let vendor = root.path().join("zsh/vendor");
    fs::create_dir_all(&vendor).unwrap();
    fs::write(vendor.join(".git"), "gitdir: ../../.modules/vendor\n").unwrap();
    fs::write(vendor.join("plugin.zsh"), "( return 1 )\n").unwrap();

    let git = tempfile::tempdir().unwrap();
    let worktree = tree_pairs(&[("lib/own.zsh", "( return 1 )\n")]);
    let gitdir = format!("gitdir: {}\n", git.path().display());
    fs::write(worktree.path().join(".git"), gitdir).unwrap();
    let rc = worktree.path().join("zsh/rc.zsh");
    fs::create_dir_all(rc.parent().unwrap()).unwrap();
    let sourced = format!(
        "source {}\nsource {}\n",
        vendor.join("plugin.zsh").display(),
        worktree.path().join("lib/own.zsh").display()
    );
    fs::write(&rc, sourced).unwrap();
    let config = root.path().join("config.toml");
    let text = fs::read_to_string(&config).unwrap().replace(
        "source = \"zsh/rc.zsh\"",
        &format!("source = \"{}\"", rc.display()),
    );
    fs::write(&config, text).unwrap();

    let built = notes(root.path());
    let warns = |name: &str| built.warnings.iter().any(|note| note.contains(name));
    let skips = |name: &str| built.skipped.iter().any(|note| note.contains(name));
    assert!(skips("plugin.zsh") && !warns("plugin.zsh"), "{built:?}");
    assert!(warns("own.zsh") && !skips("own.zsh"), "{built:?}");
}

#[test]
fn wordcode_compiled_from_an_older_bundle_is_discarded() {
    let root = fixture();
    assert!(build(root.path(), &[]).success());
    let bundle = root.path().join(".cache/build/zshrc.zsh");
    let wordcode = root.path().join(".cache/build/zshrc.zsh.zwc");
    let compile_line = |text: &str| {
        text.lines()
            .nth(1)
            .and_then(|line| line.strip_suffix(" &! }"))
            .map(|line| format!("{line} }}"))
            .unwrap()
    };
    let older = compile_line(&fs::read_to_string(&bundle).unwrap());
    fs::write(root.path().join("zsh/parts/60-new.zsh"), "added=1\n").unwrap();
    assert!(build(root.path(), &[]).success());
    let current = compile_line(&fs::read_to_string(&bundle).unwrap());
    assert_ne!(older, current);
    fs::remove_file(&wordcode).unwrap();

    assert_ne!(
        Bin::new("zsh").args(["-fc", &older]).run().code(),
        Some(127)
    );
    assert!(!wordcode.exists());
    assert!(Bin::new("zsh").args(["-fc", &current]).run().success());
    assert!(wordcode.exists());
}

#[test]
fn a_rewritten_bundle_never_keeps_its_old_wordcode() {
    let root = fixture();
    assert!(build(root.path(), &[]).success());
    let wordcode = root.path().join(".cache/build/zshrc.zsh.zwc");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    fs::File::open(&wordcode)
        .unwrap()
        .set_modified(later)
        .unwrap();
    fs::write(root.path().join("zsh/parts/60-new.zsh"), "added=1\n").unwrap();
    assert!(build(root.path(), &[]).success());
    let added = shell(root.path(), true, "print -r -- ${added-unset}", &[]);
    assert_eq!(added.stdout, "1\n", "{added:?}");
}

#[test]
fn a_function_defined_after_an_alias_of_its_name_fails_the_build() {
    let root = fixture();
    let part = root.path().join("zsh/parts/50-alias.zsh");
    fs::write(
        &part,
        "has_cmd probe && alias cat=probe\nfunction cat { :; }\n[[ $UNDECIDED == x ]] && alias ls=probe\nls() { :; }\nif has_cmd probe; then\n  cat() { :; }\nfi\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(!built.success());
    assert_eq!(
        built.stderr.trim_end(),
        format!(
            "dot-zsh: {}:6: cat: alias redefined as function",
            part.display()
        )
    );
}

#[test]
fn each_redefinition_is_its_own_error_line() {
    let root = fixture();
    let part = root.path().join("zsh/parts/50-alias.zsh");
    fs::write(
        &part,
        "has_cmd probe && alias cat=probe\ncat() { :; }\nalias ls=probe\nls() { :; }\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(!built.success());
    let part = part.display();
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {part}:2: cat: alias redefined as function\ndot-zsh: {part}:4: ls: alias redefined as function\n"
        )
    );
}

#[test]
fn a_function_may_take_the_name_of_an_unaliased_or_suffix_alias() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-alias.zsh"),
        "alias cat=probe\nunalias cat\ncat() { :; }\nalias -s txt=probe\ntxt() { :; }\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{}", built.stderr);
}

#[test]
fn bundled_functions_report_where_they_were_defined() {
    let root = fixture();
    assert!(build(root.path(), &[]).success());
    let zero = root.path().join("zsh/parts/20-zero.zsh");
    let located = build(
        root.path(),
        &["where", "f_zero", "tool_completion", "missing"],
    );
    assert!(!located.success());
    assert!(
        located
            .stdout
            .contains(&format!("f_zero  {}:4", zero.display())),
        "{}",
        located.stdout
    );
    assert!(
        located
            .stdout
            .contains(".cache/dot-zsh/eval/tool-completion.zsh:2"),
        "{}",
        located.stdout
    );
    assert!(
        located.stderr.contains("missing: not a bundled function"),
        "{}",
        located.stderr
    );

    let lookup = "type f_zero; whence -v f_zero; whence -w f_zero; f() { type -a f_zero }; f; type nosuch; print status=$?";
    let run = |bundle: bool| {
        let mut command = Bin::new("zsh")
            .args([
                "-fc",
                &format!("source zsh/env.zsh; source zsh/rc.zsh; {lookup}"),
            ])
            .current_dir(root.path())
            .home(root.path())
            .env("PATH", path(root.path()))
            .env("PROBE_LOG", root.path().join("run.log"));
        if !bundle {
            command = command.env("NO_BUNDLE", "1");
        }
        command.run().stdout
    };
    let sources = run(false);
    let bundle = run(true);
    assert_eq!(
        bundle,
        sources.replace(
            &format!("from {}", zero.display()),
            &format!("from {}:4", zero.display())
        )
    );
    assert!(bundle.contains("f_zero: function"), "{bundle}");
    assert!(bundle.ends_with("nosuch not found\nstatus=1\n"), "{bundle}");
}

const ATUIN: &str = "#!/bin/sh\necho atuin >> \"$PROBE_LOG\"\nprintf '%012x712389abcdef01234567\\n' $(( $(date +%s) * 1000 ))\n";

const SESSIONS: &str =
    "export ATUIN_SESSION=$(atuin uuid)\nsessions() {\n  repeat $1 ids+=(\"$(atuin uuid)\")\n}\n";

fn session_fixture(atuin: Option<&str>) -> tempfile::TempDir {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-session.zsh"), SESSIONS).unwrap();
    if let Some(atuin) = atuin {
        executable(&root.path().join("bin/atuin"), atuin);
    }
    root
}

fn unix_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

#[test]
fn atuin_session_ids_are_made_natively_like_atuin_uuid() {
    let root = session_fixture(Some(ATUIN));
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(
        bundle.contains(
            "ATUIN_SESSION=${${:-$((_dot_zsh_uuid7()))}:+${_dot_zsh_uuid:-$(atuin uuid)}}"
        ),
        "{bundle}"
    );

    let before = unix_millis();
    let ran = shell(
        root.path(),
        true,
        "sessions 500; print -rl -- $ATUIN_SESSION $ids",
        &[],
    );
    let after = unix_millis();
    assert!(ran.success() && ran.stderr.is_empty(), "{ran:?}");
    assert_eq!(log(root.path()), "");
    let ids: Vec<&str> = ran.stdout.lines().collect();
    assert_eq!(ids.len(), 501);
    for id in &ids {
        let form = id.len() == 32
            && id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            && id.as_bytes()[12] == b'7'
            && id.as_bytes()[13] <= b'7'
            && matches!(id.as_bytes()[16], b'8' | b'9' | b'a' | b'b');
        assert!(form, "{id}");
    }
    let values: Vec<u128> = ids
        .iter()
        .map(|id| u128::from_str_radix(id, 16).unwrap())
        .collect();
    let millis: Vec<u128> = values.iter().map(|value| value >> 80).collect();
    assert!(
        millis.windows(2).all(|pair| pair[0] <= pair[1]),
        "{millis:?}"
    );
    assert!(
        before <= millis[0] && millis[500] <= after,
        "{before} {millis:?} {after}"
    );
    assert_eq!(
        ids.iter().collect::<std::collections::BTreeSet<_>>().len(),
        501
    );

    let low = (1u128 << 80) - 1;
    let fixed_ones = (0b0111 << 76) | (1 << 63);
    let fixed_zeros = (1 << 79) | (1 << 75) | (1 << 62);
    let all = values.iter().fold(low, |all, value| all & value);
    let any = values.iter().fold(0, |any, value| any | (value & low));
    assert_eq!(all, fixed_ones, "{all:#x}");
    assert_eq!(any, low & !fixed_zeros, "{any:#x}");
}

#[test]
fn atuin_uuid_still_runs_from_the_sources_or_when_the_native_code_fails() {
    let root = session_fixture(Some(ATUIN));
    assert!(build(root.path(), &[]).success());
    let sources = shell(root.path(), false, "sessions 1; print -rl -- $ids", &[]);
    assert!(
        sources.stdout.ends_with("712389abcdef01234567\n"),
        "{sources:?}"
    );
    assert_eq!(log(root.path()), "probe\ntool\natuin\natuin\n");

    fs::remove_file(root.path().join("run.log")).unwrap();
    let failing = shell(
        root.path(),
        true,
        "sysread() { return 5 }; sessions 2; print -rl -- $ATUIN_SESSION $ids",
        &[],
    );
    let ids: Vec<&str> = failing.stdout.lines().collect();
    assert_eq!(ids.len(), 3, "{failing:?}");
    assert!(!ids[0].ends_with("712389abcdef01234567"), "{ids:?}");
    assert!(
        ids[1..]
            .iter()
            .all(|id| id.ends_with("712389abcdef01234567")),
        "{ids:?}"
    );
    assert_eq!(log(root.path()), "atuin\natuin\n");
}

#[test]
fn atuin_uuid_is_left_to_run_when_it_prints_another_form_or_is_missing() {
    let hyphenated = "#!/bin/sh\necho 01a120c9-8fed-74a3-beea-dec383fcc3b8\n";
    for atuin in [Some(hyphenated), None] {
        let root = session_fixture(atuin);
        let built = build_on(root.path(), &bare_path(root.path()), &[]);
        assert!(built.success(), "{built:?}");
        assert_eq!(
            built
                .stderr
                .contains("atuin uuid: unexpected output; left to runtime"),
            atuin.is_some(),
            "{}",
            built.stderr
        );
        let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
        assert!(
            bundle.contains("export ATUIN_SESSION=$(atuin uuid)\n"),
            "{bundle}"
        );
        assert!(!bundle.contains("_dot_zsh_uuid"), "{bundle}");
    }
}

#[test]
fn atuin_uuid_on_an_unknown_search_path_is_tried_on_the_builds_own() {
    for atuin in [Some(ATUIN), None] {
        let root = session_fixture(atuin);
        fs::write(
            root.path().join("zsh/parts/45-path.zsh"),
            "[[ -n $MAYBE ]] && path+=($HOME/other)\n",
        )
        .unwrap();
        let on = match atuin {
            Some(_) => path(root.path()),
            None => bare_path(root.path()),
        };
        let built = build_on(root.path(), &on, &[]);
        assert!(built.success() && built.stderr.is_empty(), "{built:?}");
        let native = bundle_text(root.path()).contains("_dot_zsh_uuid7");
        assert_eq!(native, atuin.is_some());
    }
}

fn build_log(root: &Path) -> String {
    fs::read_to_string(root.join("build.log")).unwrap_or_default()
}

#[test]
fn command_output_is_kept_until_the_program_or_its_checkout_changes() {
    let root = session_fixture(Some(ATUIN));
    let log = root.path().join("build.log");
    let head = root.path().join(".git/HEAD");
    fs::create_dir_all(head.parent().unwrap()).unwrap();
    fs::write(&head, "abc\n").unwrap();
    assert!(build(root.path(), &["--dry-run"]).success());
    assert!(!root.path().join(".cache/build/commands.json").exists());
    fs::remove_file(&log).unwrap();
    assert!(build(root.path(), &[]).success());
    assert_eq!(build_log(root.path()), "probe\ntool\natuin\n");

    fs::remove_file(&log).unwrap();
    let again = build(root.path(), &[]);
    assert!(again.stdout.contains("current"), "{}", again.stdout);
    assert_eq!(build_log(root.path()), "");

    executable(
        &root.path().join("bin/tool"),
        &TOOL.replace("tool_zero", "tool_zero2"),
    );
    let changed = build(root.path(), &[]);
    assert!(changed.stdout.contains("updated"), "{}", changed.stdout);
    assert_eq!(build_log(root.path()), "tool\n");

    fs::remove_file(&log).unwrap();
    fs::write(&head, "def\n").unwrap();
    assert!(build(root.path(), &[]).success());
    assert_eq!(build_log(root.path()), "probe\ntool\natuin\n");
}

fn bundle_text(root: &Path) -> String {
    fs::read_to_string(root.join(".cache/build/zshrc.zsh")).unwrap()
}

fn same(root: &Path, report: &str) -> String {
    let sources = shell(root, false, report, &[]);
    let bundle = shell(root, true, report, &[]);
    assert!(
        sources.success() && bundle.success(),
        "{sources:?} {bundle:?}"
    );
    assert_eq!(bundle.stdout, sources.stdout);
    bundle.stdout
}

const COMMANDS: &str = r"if has_cmd absent; then
  arm=absent
elif (( $+commands[probe] )); then
  arm=probe
else
  arm=none
fi
has_cmd absent && skipped=1
skipped_status=$?
(( ! ${+commands[probe]} )) ||
  kept=1
if has_cmd absent || has_cmd probe; then
  either=1
fi
if (( $+commands[absent] )); then
  dropped=1
fi
[[ -z $unset_var ]] && by_var=1
";

#[test]
fn command_tests_decided_at_build_time_leave_only_the_code_that_runs() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-commands.zsh"), COMMANDS).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    for gone in [
        "has_cmd absent",
        "commands[probe]",
        "commands[absent]",
        "arm=absent",
        "arm=none",
        "skipped=1",
        "dropped=1",
    ] {
        assert!(!bundle.contains(gone), "{gone}: {bundle}");
    }
    for kept in [
        "  arm=probe\n",
        "! :\nskipped_status=$?\n",
        "\nkept=1\n",
        "  either=1\n",
        "[[ -z $unset_var ]] && by_var=1\n",
    ] {
        assert!(bundle.contains(kept), "{kept}: {bundle}");
    }
    let report = same(
        root.path(),
        r#"print -r -- "arm=$arm skipped=${skipped-unset}:$skipped_status kept=$kept either=$either dropped=${dropped-unset} by_var=$by_var""#,
    );
    assert!(
        report.contains("arm=probe skipped=unset:1 kept=1 either=1 dropped=unset by_var=1"),
        "{report}"
    );
}

const CHAINS: &str = r"has_cmd probe && has_cmd tool && both() {
  print -r -- both
}
has_cmd probe && has_cmd absent && never=1
and_status=$?
has_cmd probe || has_cmd nowhere || never=1
or_status=$?
has_cmd probe && ! has_cmd absent && [[ -n $HOME ]] && by_var=1
has_cmd absent || has_cmd probe && mixed=1
has_cmd probe && has_cmd absent || other=1
has_cmd absent && never=1 || fallback=1
has_cmd probe && has_cmd tool && seen=$?
";

#[test]
fn tests_that_lead_a_longer_chain_are_decided_one_after_another() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-chains.zsh"), CHAINS).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    for kept in [
        "\nboth() {\n  print -r -- both\n}\n! :\nand_status=$?\n:\nor_status=$?\n",
        "\n[[ -n $HOME ]] && by_var=1\nmixed=1\nother=1\n",
        "\nhas_cmd absent && never=1 || fallback=1\n",
        "\nhas_cmd probe && has_cmd tool && seen=$?\n",
    ] {
        assert!(bundle.contains(kept), "{kept}: {bundle}");
    }
    let report = same(
        root.path(),
        r#"print -r -- "$(both) never=${never-no} $and_status $or_status by_var=$by_var mixed=$mixed other=$other fallback=$fallback seen=$seen""#,
    );
    assert!(
        report.contains("both never=no 1 0 by_var=1 mixed=1 other=1 fallback=1 seen=0"),
        "{report}"
    );
}

const LISTED: &str = r#"has_cmd plain && plain=1
(( $+commands[folder] )) && folder=1
has_cmd behind && behind=1
has_cmd dotted && dotted=1
has_cmd Probe && miscased=1
has_cmd probe && found=1
look() { (( $+commands[$1] )) }
look tool
unhash tool
has_cmd tool && unhashed=1
path=("$HOME/bin" /usr/bin /bin)
commands[made]=/bin/ls
has_cmd made && made=1
path=("$HOME/bin" /usr/bin /bin)
unsetopt hash_list_all
has_cmd probe && unscanned=1
"#;

#[test]
fn a_name_zsh_lists_but_would_not_run_is_left_to_zsh() {
    let root = fixture();
    let bin = root.path().join("bin");
    fs::write(bin.join("plain"), "not a program\n").unwrap();
    fs::create_dir(bin.join("folder")).unwrap();
    fs::write(bin.join("behind"), "not a program\n").unwrap();
    fs::create_dir_all(root.path().join("more")).unwrap();
    executable(&root.path().join("more/behind"), "#!/bin/sh\n");
    fs::create_dir_all(root.path().join("other")).unwrap();
    executable(&root.path().join("other/dotted"), "#!/bin/sh\n");
    fs::write(
        root.path().join("zsh/parts/45-path.zsh"),
        "path+=(\"$HOME/more\" \"$HOME/bin/../other\")\n",
    )
    .unwrap();
    let part = root.path().join("zsh/parts/50-listed.zsh");
    let (listed, _) = LISTED.split_once("look() {").unwrap();
    fs::write(&part, listed).unwrap();
    assert!(build(root.path(), &[]).success());
    let bundle = bundle_text(root.path());
    for kept in [
        "has_cmd plain && plain=1\n",
        "(( $+commands[folder] )) && folder=1\n",
        "has_cmd behind && behind=1\n",
        "has_cmd dotted && dotted=1\n",
    ] {
        assert!(bundle.contains(kept), "{kept}: {bundle}");
    }
    assert!(bundle.contains("\nfound=1\n"), "{bundle}");
    fs::write(&part, LISTED).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let bundle = bundle_text(root.path());
    for kept in [
        "has_cmd probe && found=1\n",
        "has_cmd tool && unhashed=1\n",
        "has_cmd made && made=1\n",
        "has_cmd probe && unscanned=1\n",
    ] {
        assert!(bundle.contains(kept), "{kept}: {bundle}");
    }
    let report = same(
        root.path(),
        r#"print -r -- "plain=$plain folder=$folder behind=$behind dotted=${dotted-no} miscased=${miscased-no} found=$found unhashed=${unhashed-no} made=$made unscanned=${unscanned-no}""#,
    );
    assert!(
        report.contains("plain=1 folder=1 behind=1 dotted=no")
            && report.contains("found=1 unhashed=no made=1 unscanned="),
        "{report}"
    );
}

const READS: &str = r#"() {
  local resolved="${commands[probe]:+${commands[probe]:A}}"
  typeset -g seen=$resolved
}
[[ -x "${commands[absent]:A}" ]] && compose=old || compose=new
whole=$commands[probe] counted=$+commands[probe]${+commands[absent]}
empty=(a $commands[absent] "$commands[absent]" b)
has_cmd probe && export EDITOR=$commands[probe]
or_else=${commands[absent]:-none} named=${commands[tool]:t}
if true; then
  inside=${commands[tool]:h:t}
fi
"#;

const READS_KEPT: &str = r#"tail=$commands[probe]:t
sub=$(print -r -- $commands[probe])
moved=1 path=($path) after_path=$commands[probe]
later() { print -r -- $commands[probe] }
for name in probe; do looped=$commands[$name] again=$commands[probe]; done
[[ -n $HOME ]] && second=$commands[tool]
unset_or=${commands[absent]-unset}
setopt ksh_arrays
ksh=${commands[probe]}
unsetopt ksh_arrays
setopt no_unset
strict=${commands[absent]:-none}
strict_count=$+commands[absent]
: "$commands[tool]"
unsetopt no_unset
"#;

#[test]
fn reads_of_the_command_table_a_statement_makes_first_are_answered_by_the_build() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-reads.zsh"), READS).unwrap();
    fs::write(root.path().join("zsh/parts/51-kept.zsh"), READS_KEPT).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    let (probe, tool) = (root.path().join("bin/probe"), root.path().join("bin/tool"));
    let (probe, tool) = (probe.display(), tool.display());
    let answered = [
        format!("  local resolved=\"${{${{:-\"{probe}\"}}:+${{${{:-\"{probe}\"}}:A}}}}\"\n"),
        "[[ -x \"${${:-}:A}\" ]] && compose=old || compose=new\n".to_string(),
        format!("whole=${{:-\"{probe}\"}} counted=${{:-1}}${{:-0}}\n"),
        "empty=(a ${:-} \"${:-}\" b)\n".to_string(),
        format!("\nexport EDITOR=${{:-\"{probe}\"}}\n"),
        format!("or_else=${{${{:-}}:-none}} named=${{${{:-\"{tool}\"}}:t}}\n"),
        format!("  inside=${{${{:-\"{tool}\"}}:h:t}}\n"),
        "strict=${${:-}:-none}\nstrict_count=${:-0}\n".to_string(),
        format!(": \"${{:-\"{tool}\"}}\"\n"),
    ];
    for line in &answered {
        assert!(bundle.contains(line.as_str()), "{line}: {bundle}");
    }
    for line in READS_KEPT.lines().take(9) {
        assert!(bundle.contains(&format!("\n{line}\n")), "{line}: {bundle}");
    }
    let report = r#"hash >| $HOME/table; print -r -- "$seen $compose $whole $counted $#empty $EDITOR $or_else $named $inside|$tail $sub $after_path $(later) $looped $again $second $unset_or $ksh $strict $strict_count table=${#${(f)"$(<$HOME/table)"}}""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    let (listed, unlisted) = sources.stdout.rsplit_once(" table=").unwrap();
    assert_eq!(bundle.stdout.rsplit_once(" table=").unwrap().0, listed);
    let resolved = fs::canonicalize(root.path().join("bin/probe")).unwrap();
    let resolved = resolved.display();
    assert_eq!(
        listed,
        format!(
            "{resolved} new {probe} 10 3 {probe} none tool bin|probe {probe} {probe} {probe} {probe} {probe} {tool} unset {probe} none 0"
        )
    );
    assert_ne!(unlisted.trim(), "0", "{sources:?}");
}

const LED: &str = r#"() {
  (( $+functions[probe] )) && return 1
  local resolved="${commands[probe]:+${commands[probe]:A}}"
  typeset -g led=$resolved
  return 1
} || behind=$(command -v tool) || never=1
() {
  typeset -g own=$1 inner=$commands[tool]
} "$commands[tool]" && argued=1
() {
  path=(/nonexistent)
} && moved=${commands[tool]:-none}
path=($HOME/bin /usr/bin /bin)
print -r -- lead | () {
  typeset -g piped=$commands[tool]
} || never=2
[[ -n $unknown ]] || () {
  typeset -g second=$commands[tool]
} || never=3
"#;

const LED_NAMED: &str = r#"() {
  typeset -g here=$commands[tool] file=${(%):-%x}
  return 1
} || after="${(%):-%x}"
() {
  typeset -g alone=$commands[tool]
  typeset -g alone_file=${(%):-%x}
}
"#;

#[test]
fn an_anonymous_function_in_front_of_a_chain_has_its_lines_compiled() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-led.zsh"), LED).unwrap();
    fs::write(root.path().join("zsh/parts/51-named.zsh"), LED_NAMED).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    let (probe, tool) = (root.path().join("bin/probe"), root.path().join("bin/tool"));
    let (probe, tool) = (probe.display(), tool.display());
    let named = root.path().join("zsh/parts/51-named.zsh");
    let named = named.display();
    let compiled = [
        format!("  local resolved=\"${{${{:-\"{probe}\"}}:+${{${{:-\"{probe}\"}}:A}}}}\"\n"),
        format!("}} || behind={tool} || never=1\n"),
        format!(
            "  typeset -g own=$1 inner=${{:-\"{tool}\"}}\n}} \"$commands[tool]\" && argued=1\n"
        ),
        "} && moved=${commands[tool]:-none}\n".to_string(),
        "  typeset -g piped=$commands[tool]\n".to_string(),
        "  typeset -g second=$commands[tool]\n".to_string(),
        format!("  typeset -g here=$commands[tool] file={named}\n"),
        format!("}} || after=\"{named}\"\n"),
        format!("  typeset -g alone=$commands[tool]\n  typeset -g alone_file={named}\n"),
    ];
    for line in &compiled {
        assert!(bundle.contains(line.as_str()), "{line}: {bundle}");
    }
    let report = r#"print -r -- "${led:t} ${behind:t} ${own:t} ${inner:t} $argued $moved ${piped:t} ${second:t} [$never] ${here:t} ${file:t} ${after:t} ${alone:t} ${alone_file:t}""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    assert_eq!(bundle.stdout, sources.stdout);
    assert_eq!(
        sources.stdout,
        "probe tool tool tool 1 none tool tool [] tool 51-named.zsh 51-named.zsh tool 51-named.zsh\n"
    );
}

fn later_choice(root: &Path, guarded: &str) {
    for name in ["a", "b"] {
        fs::create_dir_all(root.join(name)).unwrap();
        fs::write(root.join(name).join("x.zsh"), format!("which={name}\n")).unwrap();
    }
    fs::write(root.join("zsh/parts/50-guarded.zsh"), guarded).unwrap();
    fs::write(
        root.join("zsh/parts/60-later.zsh"),
        "dir=${dir:-$HOME/b}\nsource $dir/x.zsh\n",
    )
    .unwrap();
}

const EARLY_RETURNS: &[&str] = &[
    "[[ -n $UNKNOWN ]] && return\ndir=$HOME/a\n",
    "if [[ -n $UNKNOWN ]]; then\n  return\nfi\ndir=$HOME/a\n",
    "choose() { [[ -n $UNKNOWN ]] && return; dir=$HOME/a }\nchoose\n",
    "{\n  [[ -n $UNKNOWN ]] && return\n  dir=$HOME/a\n} always {\n  seen=1\n}\n",
    "eval '[[ -n $UNKNOWN ]] && return'\ndir=$HOME/a\n",
    "pick() {\n  for dir in $HOME/a $HOME/b; do\n    [[ -n $UNKNOWN ]] && return\n  done\n}\npick\n",
];

#[test]
fn code_after_a_file_or_function_that_may_return_early_starts_from_either_place() {
    let report = r#"print -r -- "$which""#;
    for part in EARLY_RETURNS {
        let root = fixture();
        later_choice(root.path(), part);
        assert!(build(root.path(), &[]).success());
        let bundle = bundle_text(root.path());
        assert!(bundle.contains("source $dir/x.zsh"), "{part}: {bundle}");
        let run = |bundle: bool, unknown: &str| {
            shell(root.path(), bundle, report, &[("UNKNOWN", unknown)]).stdout
        };
        assert_eq!(run(true, ""), run(false, ""), "{part}");
        assert_eq!(run(true, "set"), run(false, "set"), "{part}");
        assert_ne!(run(false, ""), run(false, "set"), "{part}");
    }
    let root = fixture();
    let decided = "dir=$HOME/a\n[[ -n $UNKNOWN ]] && return\n[[ -n $dir ]] || return\nlate=1\n";
    later_choice(root.path(), decided);
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(!bundle_text(root.path()).contains("source $dir/x.zsh"));
    assert_eq!(same(root.path(), report), "a\n");
}

const MAY_BE_FUNCTIONS: &[&str] = &[
    "[[ -n $UNKNOWN ]] && pick() { dir=$HOME/a }\npick 2>/dev/null\n",
    "pick() { dir=$HOME/b }\n[[ -n $UNKNOWN ]] && pick() { dir=$HOME/a }\npick\n",
    "pick() { dir=$HOME/a }\n[[ -n $UNKNOWN ]] || unfunction pick\npick 2>/dev/null\n",
    "[[ -n $UNKNOWN ]] && echo() { dir=$HOME/a }\necho -n ''\n",
    "[[ -n $UNKNOWN ]] && uname() { dir=$HOME/a }\nuname >/dev/null\n",
    "[[ -n $UNKNOWN ]] && pick() { dir=$HOME/a; return 1; dir=$HOME/b }\npick 2>/dev/null\n",
    "inner() { dir=$HOME/a }\n[[ -n $UNKNOWN ]] && pick() { inner }\npick 2>/dev/null\n",
    "[[ -n $UNKNOWN ]] && pick() { dir=$HOME/a }\nouter() { pick 2>/dev/null }\nouter\n",
];

#[test]
fn a_call_of_a_function_only_some_paths_define_runs_each_body_it_may_have() {
    let report = r#"print -r -- "$which ${after-unset}""#;
    for part in MAY_BE_FUNCTIONS {
        let root = fixture();
        later_choice(root.path(), &format!("{part}source $CONF/after.zsh\n"));
        fs::write(root.path().join("zsh/after.zsh"), "after=1\n").unwrap();
        let built = build(root.path(), &[]);
        let unread = built.stderr.contains("function not read");
        assert!(built.success() && !unread, "{part}: {built:?}");
        let bundle = bundle_text(root.path());
        assert!(bundle.contains("\nafter=1\n"), "{part}: {bundle}");
        assert!(bundle.contains("source $dir/x.zsh"), "{part}: {bundle}");
        let run = |bundle: bool, unknown: &str| {
            shell(root.path(), bundle, report, &[("UNKNOWN", unknown)]).stdout
        };
        assert_eq!(run(false, ""), "b 1\n", "{part}");
        assert_eq!(run(false, "set"), "a 1\n", "{part}");
        assert_eq!(run(true, ""), "b 1\n", "{part}");
        assert_eq!(run(true, "set"), "a 1\n", "{part}");
    }
}

// the code, and what a later file is chosen by without and with `UNKNOWN` set
const DIRECTORY_HOOKS: &[(&str, &str, &str)] = &[
    (
        "pick() { dir=$HOME/a }\nchpwd_functions=(pick)\ncd $HOME/missing 2>/dev/null\n",
        "b",
        "b",
    ),
    (
        "pick() { dir=$HOME/a }\nchpwd_functions=(pick)\n[[ -n $UNKNOWN ]] && cd $HOME\n",
        "b",
        "a",
    ),
    (
        "pick() { dir=$HOME/a }\n[[ -n $UNKNOWN ]] && chpwd_functions+=(pick)\ncd $HOME\n",
        "b",
        "a",
    ),
    (
        "[[ -n $UNKNOWN ]] && pick() { dir=$HOME/a }\nchpwd_functions=(pick)\ncd $HOME\n",
        "b",
        "a",
    ),
    (
        "[[ -n $UNKNOWN ]] && chpwd() { dir=$HOME/a }\ncd $HOME\n",
        "b",
        "a",
    ),
    (
        "pick() { dir=$HOME/a }\nother() { : }\nchpwd_functions=(other)\n[[ -n $UNKNOWN ]] && chpwd_functions[1]=pick\ncd $HOME\n",
        "b",
        "a",
    ),
    (
        "pick() { dir=$HOME/a }\nother() { : }\n[[ -n $UNKNOWN ]] && chpwd_functions+=(other)\n[[ -n $UNKNOWN ]] && chpwd_functions=(pick \"${chpwd_functions[@]}\")\ncd $HOME\n",
        "b",
        "a",
    ),
    (
        "pick() { dir=$HOME/a }\nother() { : }\n[[ -n $UNKNOWN ]] && chpwd_functions+=(other)\nautoload -Uz add-zsh-hook\n[[ -n $UNKNOWN ]] && add-zsh-hook chpwd pick\ncd $HOME\n",
        "b",
        "a",
    ),
    (
        "first() { seen=1 }\nsecond() { [[ -n $seen ]] && dir=$HOME/a }\n[[ -n $UNKNOWN ]] && chpwd_functions+=(first)\nchpwd_functions+=(second)\ncd $HOME\n",
        "b",
        "a",
    ),
    (
        "pick() { dir=$HOME/a }\nchpwd_functions=(pick)\n[[ -n $UNKNOWN ]] && pushd $HOME >/dev/null\n",
        "b",
        "a",
    ),
    (
        "pick() { dir=$HOME/a }\n[[ -n $UNKNOWN ]] && chpwd_functions+=(pick)\ncd -q $HOME\n",
        "b",
        "b",
    ),
];

#[test]
fn a_directory_change_may_run_each_function_its_hooks_may_name() {
    let report = r#"print -r -- "$which ${after-unset}""#;
    for (part, without, with) in DIRECTORY_HOOKS {
        let root = fixture();
        later_choice(root.path(), &format!("{part}source $CONF/after.zsh\n"));
        fs::write(root.path().join("zsh/after.zsh"), "after=1\n").unwrap();
        let built = build(root.path(), &[]);
        let lost = ["chpwd_functions unknown", "function not read"];
        let lost = lost.iter().any(|note| built.stderr.contains(note));
        assert!(built.success() && !lost, "{part}: {built:?}");
        assert!(
            bundle_text(root.path()).contains("\nafter=1\n"),
            "{part}: {built:?}"
        );
        for (unknown, which) in [("", without), ("set", with)] {
            let sources = shell(root.path(), false, report, &[("UNKNOWN", unknown)]);
            let bundle = shell(root.path(), true, report, &[("UNKNOWN", unknown)]);
            assert_eq!(
                sources.stdout,
                format!("{which} 1\n"),
                "{part}: {sources:?}"
            );
            assert_eq!(bundle.stdout, sources.stdout, "{part}: {bundle:?}");
        }
    }
}

#[test]
fn a_hook_array_code_the_build_cannot_read_may_have_added_to_ends_what_it_knows() {
    let root = fixture();
    later_choice(
        root.path(),
        "pick() { dir=$HOME/a }\nset -A chpwd_functions ${=UNKNOWN}\ncd $HOME\n",
    );
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("cd: chpwd_functions unknown; nothing known after it")
    );
    let report = r#"print -r -- "$which""#;
    for (unknown, which) in [("", "b\n"), ("pick", "a\n")] {
        let sources = shell(root.path(), false, report, &[("UNKNOWN", unknown)]);
        let bundle = shell(root.path(), true, report, &[("UNKNOWN", unknown)]);
        assert_eq!(sources.stdout, which, "{sources:?}");
        assert_eq!(bundle.stdout, sources.stdout, "{bundle:?}");
    }
}

#[test]
fn a_function_zsh_asks_for_directory_names_runs_where_the_build_does_not_know() {
    let report = r#"print -r -- "$which""#;
    let namer = "{ [[ $1 == [nd] ]] && dir=$HOME/a; reply=($HOME 1); return 0 }";
    for (registered, asked) in [
        (format!("zsh_directory_name() {namer}"), ": ~[here]"),
        (format!("zsh_directory_name() {namer}"), "shown=${(%):-%~}"),
        (
            format!("namer() {namer}\nzsh_directory_name_functions+=(namer)"),
            "shown=${(D)HOME}",
        ),
        (
            format!(
                "namer() {namer}\nautoload -Uz add-zsh-hook\nadd-zsh-hook zsh_directory_name namer"
            ),
            "print -D $HOME >/dev/null",
        ),
    ] {
        let root = fixture();
        later_choice(root.path(), &format!("{registered}\n{asked}\n"));
        let built = build(root.path(), &[]);
        let note = "zsh_directory_name: runs code at points it does not know";
        assert!(
            built.success() && built.stderr.contains(note),
            "{asked}: {built:?}"
        );
        let sources = shell(root.path(), false, report, &[]);
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(sources.stdout, "a\n", "{asked}: {sources:?}");
        assert_eq!(bundle.stdout, sources.stdout, "{asked}: {bundle:?}");
    }
}

const REFUSED_WORDS: &[&str] = &[
    ": $HOME/nonexistent/*\n",
    "files=($HOME/nonexistent/*.zsh)\n",
    "typeset -a files=($HOME/nonexistent/*.zsh)\n",
    "for file in $HOME/nonexistent/*; do seen=$file; done\n",
    "inner() { : $HOME/nonexistent/* }\nouter() { inner; outer_ran=1 }\nouter\n",
    ": ~no-such-user-or-directory\n",
    ": =no-such-command\n",
    ": $HOME/bin/pro[\n",
    ": $HOME/nonexistent/*(^N)\n",
    ": $HOME/nonexistent/*(oN)\n",
    ": > $HOME/nonexistent/*\n",
    ": $UNKNOWN/nonexistent/*\n",
];

const EXPANDED_WORDS: &str = r#": $HOME/nonexistent/*(N) $HOME/bin/pro* $HOME/nonexistent/*(.N)
typeset -a names=(one two)
typeset pattern=$HOME/nonexistent/*
scalar=$HOME/nonexistent/*
noglob : $HOME/nonexistent/*
: "$HOME/nonexistent/*" '*' \* $scalar ~/bin
[[ $scalar == *nonexistent* ]]
dir=$HOME/a
"#;

#[test]
fn a_word_zsh_may_refuse_to_expand_may_end_its_file_there() {
    let report = r#"print -r -- "$which""#;
    for refused in REFUSED_WORDS {
        let root = fixture();
        later_choice(root.path(), &format!("{refused}dir=$HOME/a\n"));
        assert!(build(root.path(), &[]).success());
        let bundle = bundle_text(root.path());
        assert!(bundle.contains("source $dir/x.zsh"), "{refused}: {bundle}");
        let sources = shell(root.path(), false, report, &[]);
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(bundle.stdout, sources.stdout, "{refused}");
        assert_eq!(sources.stdout, "b\n", "{refused}: {sources:?}");
    }
    let root = fixture();
    later_choice(root.path(), EXPANDED_WORDS);
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(!bundle_text(root.path()).contains("source $dir/x.zsh"));
    assert_eq!(same(root.path(), report), "a\n");
}

const ZSH_GUARDS: &str = r#"[ -n "$ZSH_VERSION" ] || { print no zsh; return 1 }
[[ -n $ZSH_VERSION ]] || return 1
[ -z "${ZSH_VERSION:-}" ] && return 1
[[ "$(emulate)" = zsh ]] || {
  print emulated
  return 1
}
dir=$HOME/a
"#;

const UNDECIDED_GUARDS: &[&str] = &[
    "ZSH_VERSION=$UNKNOWN\n[ -n \"$ZSH_VERSION\" ] || return 1\ndir=$HOME/a\n",
    "[[ -n ${ZSH_VERSION:+$UNKNOWN} ]] || return 1\ndir=$HOME/a\n",
    "[ -n $UNKNOWN ] || return 1\ndir=$HOME/a\n",
    "emulate sh\n[[ \"$(emulate)\" = zsh ]] || return 1\ndir=$HOME/a\n",
    "guard() { [[ \"$(emulate)\" = zsh ]] || return 1; dir=$HOME/a }\nguard\n",
    "trap 'ZSH_VERSION=' USR1\n[[ -n $UNKNOWN ]] && kill -USR1 $$\n[[ -n $ZSH_VERSION ]] || return 1\ndir=$HOME/a\n",
    "TRAPUSR1() { ZSH_VERSION= }\n[[ -n $UNKNOWN ]] && kill -USR1 $$\n[[ -n $ZSH_VERSION ]] || return 1\ndir=$HOME/a\n",
];

#[test]
fn a_test_of_zshs_own_version_or_mode_is_decided_until_code_may_change_them() {
    let root = fixture();
    later_choice(root.path(), ZSH_GUARDS);
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(bundle.contains("\nwhich=a\n"), "{bundle}");
    assert!(!bundle.contains("source $dir/x.zsh"), "{bundle}");
    assert_eq!(same(root.path(), r#"print -r -- "$which""#), "a\n");
    for guarded in UNDECIDED_GUARDS {
        let root = fixture();
        later_choice(root.path(), guarded);
        assert!(build(root.path(), &[]).success());
        let bundle = bundle_text(root.path());
        // under another emulation the later file is not compiled at all: zsh reads it there
        let left = bundle.contains("source $dir/x.zsh")
            || (guarded.starts_with("emulate sh") && bundle.ends_with("source \"$part\"\n}\n"));
        assert!(left, "{guarded}: {bundle}");
        for unknown in ["", "set"] {
            let extra = [("UNKNOWN", unknown)];
            let report = r#"print -r -- "$which""#;
            let sources = shell(root.path(), false, report, &extra);
            let bundle = shell(root.path(), true, report, &extra);
            assert_eq!(bundle.stdout, sources.stdout, "{guarded} {unknown}");
        }
    }
}

#[test]
fn a_declaration_is_the_reserved_word_whatever_function_has_its_name() {
    for word in ["export", "typeset -g", "declare -g"] {
        let name = word.split(' ').next().unwrap();
        let root = fixture();
        let guarded = format!("{name}() {{ dir=$HOME/b }}\n{word} dir=$HOME/a\n");
        later_choice(root.path(), &guarded);
        let built = build(root.path(), &[]);
        assert!(built.success() && built.stderr.is_empty(), "{built:?}");
        let bundle = bundle_text(root.path());
        assert!(bundle.contains("\nwhich=a\n"), "{word}: {bundle}");
        assert_eq!(same(root.path(), r#"print -r -- "$which""#), "a\n");

        let called = format!("{name}() {{ dir=$HOME/b }}\n\\{word} dir=$HOME/a\n");
        later_choice(root.path(), &called);
        assert!(build(root.path(), &[]).success());
        assert_eq!(same(root.path(), r#"print -r -- "$which""#), "b\n");
    }
}

const WORD_TESTS: &str = r#"test "$HOME" || return 1
[ "$HOME" ] || return 1
test -n "$HOME" || return 1
test -z "$HOME" && return 1
test "" && return 1
test $never_set && return 1
[ $never_set ] && return 1
dir=$HOME/a
"#;

const UNDECIDED_WORD_TESTS: &[&str] = &[
    "test \"$UNKNOWN\" || return 1\ndir=$HOME/a\n",
    "[ $UNKNOWN ] || return 1\ndir=$HOME/a\n",
    "flag=-n\ntest $flag && return 1\ndir=$HOME/a\n",
    "test() { [[ -n $UNKNOWN ]] }\ntest \"$HOME\" || return 1\ndir=$HOME/a\n",
];

#[test]
fn a_test_of_one_word_is_decided_when_the_word_is_known() {
    let root = fixture();
    later_choice(root.path(), WORD_TESTS);
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(bundle.contains("\nwhich=a\n"), "{bundle}");
    assert_eq!(same(root.path(), r#"print -r -- "$which""#), "a\n");
    for guarded in UNDECIDED_WORD_TESTS {
        let root = fixture();
        later_choice(root.path(), guarded);
        assert!(build(root.path(), &[]).success());
        let bundle = bundle_text(root.path());
        assert!(bundle.contains("source $dir/x.zsh"), "{guarded}: {bundle}");
        for unknown in ["", "set"] {
            let extra = [("UNKNOWN", unknown)];
            let report = r#"print -r -- "$which""#;
            let sources = shell(root.path(), false, report, &extra);
            let bundle = shell(root.path(), true, report, &extra);
            assert_eq!(bundle.stdout, sources.stdout, "{guarded} {unknown}");
        }
    }
}

#[test]
fn a_function_named_for_a_trap_is_a_trap() {
    let root = fixture();
    let part = "TRAPDEBUG() { [[ -n $UNKNOWN ]] && ZSH_VERSION= }\n[[ -n $ZSH_VERSION ]] || return 1\ndir=$HOME/a\n";
    later_choice(root.path(), part);
    let built = build(root.path(), &[]);
    let place = root.path().join("zsh/parts/50-guarded.zsh");
    assert!(
        built.stderr.contains(&format!(
            "{}:1: TRAPDEBUG: runs code at points it does not know; nothing known after it\n",
            place.display()
        )),
        "{built:?}"
    );
    let report = r#"unfunction TRAPDEBUG; print -r -- "$which""#;
    for unknown in ["", "set"] {
        let run = |bundle| shell(root.path(), bundle, report, &[("UNKNOWN", unknown)]).stdout;
        assert_eq!(run(true), run(false), "{unknown}");
    }
}

const HIDDEN_RETURNS: &[(&str, &str)] = &[
    (
        "k=return\nseen=1\n$k\nmissed=1\n",
        "top-level return not rewritable",
    ),
    (
        "seen=1\nk=return\n[[ -n $seen ]] && $k 3\nmissed=1\n",
        "top-level return not rewritable",
    ),
    (
        "seen=1\nx='return 0'\neval $x\nmissed=1\n",
        "top-level return not rewritable",
    ),
    (
        "seen=1\neval 'return 0'\nmissed=1\n",
        "top-level return not rewritable",
    ),
    (
        "seen=1\nk=return\neval '$k'\nmissed=1\n",
        "top-level return not rewritable",
    ),
    (
        "seen=1\nalias r=return\nr\nmissed=1\n",
        "top-level return not rewritable",
    ),
    (
        "seen=1\n${NOPE:-return}\nmissed=1\n",
        "a command or eval the build cannot read may return",
    ),
    (
        "seen=1\n$nothing return\nmissed=1\n",
        "a command or eval the build cannot read may return",
    ),
    (
        "seen=1\neval \"$(print -r -- return)\"\nmissed=1\n",
        "a command or eval the build cannot read may return",
    ),
    (
        "seen=1\n[[ -n $seen ]] && alias maybe=return\n[[ -n $NOPE ]] && alias maybe=true\nmaybe\nmissed=1\n",
        "a command or eval the build cannot read may return",
    ),
];

const SHOWN_RETURNS: &str = r#"seen=1
inner() { local k=return; $k; missed=1 }
inner
() { eval 'return 0' }
$HOME/bin/probe >/dev/null
"$HOME/bin/tool" >/dev/null
eval 'evaluated=1'
if false; then $unknown; fi
return 0
$unreached
"#;

#[test]
fn a_return_the_text_of_a_file_does_not_show_keeps_the_file_a_source() {
    for (part, reason) in HIDDEN_RETURNS {
        let root = fixture();
        fs::write(root.path().join("zsh/parts/50-hidden.zsh"), part).unwrap();
        fs::write(root.path().join("zsh/parts/60-later.zsh"), "later=1\n").unwrap();
        let built = build(root.path(), &[]);
        let left = format!("zsh/parts/50-hidden.zsh: {reason}; left to runtime\n");
        assert!(
            built.success() && built.stderr.contains(&left),
            "{part}: {built:?}"
        );
        let report = r#"print -r -- "seen=$seen missed=${missed-unset} later=${later-unset}""#;
        let sources = shell(root.path(), false, report, &[]);
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(bundle.stdout, sources.stdout, "{part}");
        assert_eq!(sources.stdout, "seen=1 missed=unset later=1\n", "{part}");
    }
}

#[test]
fn a_file_whose_returns_the_text_shows_is_compiled() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-shown.zsh"), SHOWN_RETURNS).unwrap();
    let pathed = "$NOPE/bin/absent 2>/dev/null\nlater=1\n";
    fs::write(root.path().join("zsh/parts/60-later.zsh"), pathed).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    assert!(!built.stderr.contains("left to runtime"), "{built:?}");
    let report = r#"print -r -- "seen=$seen evaluated=$evaluated missed=${missed-unset} later=${later-unset}""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    assert_eq!(bundle.stdout, sources.stdout);
    assert_eq!(sources.stdout, "seen=1 evaluated=1 missed=unset later=1\n");
}

#[test]
fn a_name_the_arguments_of_an_anonymous_function_ask_of_the_prompt_is_the_files() {
    let root = fixture();
    let part = "() {\n  typeset -g passed=$1 inside=${(%):-%N}\n} \"${(%):-%N}\"\n";
    fs::write(root.path().join("zsh/parts/50-argued.zsh"), part).unwrap();
    let plain = "() {\n  typeset -g plain=$1 within=${(%):-%N}\n} word\n";
    fs::write(root.path().join("zsh/parts/51-plain.zsh"), plain).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let left = "50-argued.zsh: prompt file reference not rewritable; left to runtime";
    assert!(built.stderr.contains(left), "{built:?}");
    assert!(!built.stderr.contains("51-plain.zsh"), "{built:?}");
    let report = r#"print -r -- "${passed:t} $inside $plain $within""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    assert_eq!(bundle.stdout, sources.stdout);
    assert_eq!(sources.stdout, "50-argued.zsh (anon) word (anon)\n");
}

#[test]
fn the_command_table_is_empty_until_something_left_in_the_bundle_reads_it() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-reads.zsh"), READS).unwrap();
    assert!(build(root.path(), &[]).success());
    let report = r#"hash >| $HOME/table; print -r -- "${#${(f)"$(<$HOME/table)"}} $+commands[probe] $(whence -p probe)"; hash >| $HOME/table; print -r -- "$(( ${#${(f)"$(<$HOME/table)"}} > 0 ))""#;
    let bundle = shell(root.path(), true, report, &[]);
    let probe = root.path().join("bin/probe");
    assert_eq!(bundle.stdout, format!("0 1 {}\n1\n", probe.display()));
}

const LOOKUPS: &str = "editor=\"$(command -v probe)\"\nmode=$(emulate)\n";

#[test]
fn command_paths_and_the_emulation_are_known_at_build_time() {
    let root = fixture();
    let part = root.path().join("zsh/parts/50-lookups.zsh");
    let builtin = "printer=\"$(command -v printf)\"\n";
    fs::write(&part, format!("{LOOKUPS}{builtin}")).unwrap();
    assert!(build(root.path(), &[]).success());
    let probe = root.path().join("bin/probe");
    let expected = format!("editor=\"{}\"\nmode=zsh\n{builtin}", probe.display());
    assert!(bundle_text(root.path()).contains(&expected), "{expected}");
    let report = same(
        root.path(),
        r#"print -r -- "editor=$editor mode=$mode printer=$printer""#,
    );
    assert!(
        report.contains(&format!(
            "editor={} mode=zsh printer=printf",
            probe.display()
        )),
        "{report}"
    );
}

#[test]
fn command_paths_and_the_emulation_stay_lookups_once_code_may_change_them() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-lookups.zsh"),
        format!("probe() {{ :; }}\nf() {{ emulate sh; }}\n{LOOKUPS}"),
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    assert!(bundle_text(root.path()).contains(LOOKUPS));
    let report = same(root.path(), r#"print -r -- "editor=$editor mode=$mode""#);
    assert!(report.contains("editor=probe mode=zsh"), "{report}");
}

const INIT: &str = "#!/bin/sh\necho init >> \"$PROBE_LOG\"\ncase $1 in\n  --zsh) printf 'init_fn() { print -r -- initialized }\\ninit_ready=1\\n' ;;\n  --frames) printf 'init_frames=${#funcstack}\\n' ;;\nesac\n";

const SETUP: &str = "setup() {\n  local ready=1\n  eval \"$(init --zsh)\"\n}\nframes() {\n  eval \"$(init --frames)\"\n}\nsetup\nframes\n";

#[test]
fn folded_code_a_function_evaluates_is_parsed_with_the_bundle() {
    let root = fixture();
    let config = root.path().join("config.toml");
    let text = fs::read_to_string(&config).unwrap().replace(
        "\"absent --value\"",
        "\"absent --value\", \"init --zsh\", \"init --frames\"",
    );
    fs::write(&config, text).unwrap();
    executable(&root.path().join("bin/init"), INIT);
    let part = root.path().join("zsh/parts/50-setup.zsh");
    fs::write(&part, SETUP).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains(
            "  {\ninit_fn() { print -r -- initialized }\ninit_ready=1\n} always { TRY_BLOCK_ERROR=0 }\n}\n"
        ),
        "{bundle}"
    );
    assert!(!bundle.contains("$(init"), "{bundle}");
    assert_eq!(bundle.matches("eval \"${__dz").count(), 1, "{bundle}");

    let report = same(
        root.path(),
        r#"print -r -- "fn=$(init_fn) ready=$init_ready frames=$init_frames""#,
    );
    assert!(
        report.starts_with("fn=initialized ready=1 frames="),
        "{report}"
    );
    fs::remove_file(root.path().join("run.log")).unwrap();
    shell(root.path(), true, ":", &[]);
    assert_eq!(log(root.path()), "");

    let located = build(root.path(), &["where", "init_fn"]);
    assert!(
        located
            .stdout
            .contains(&format!("init_fn  {}:3", part.display())),
        "{}",
        located.stdout
    );
}

#[test]
fn what_a_condition_reads_is_unknown_after_it() {
    let root = fixture();
    fs::create_dir_all(root.path().join("zsh/opt")).unwrap();
    fs::write(root.path().join("zsh/opt/real.zsh"), "picked=real\n").unwrap();
    fs::write(root.path().join("zsh/opt/missing.zsh"), "picked=missing\n").unwrap();
    fs::write(root.path().join("choice"), "real\n").unwrap();
    fs::write(
        root.path().join("zsh/parts/50-choice.zsh"),
        "choice=missing\nif ! read -r choice < \"$HOME/choice\"; then\n  :\nfi\nsource \"$CONF/opt/$choice.zsh\"\n",
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    let report = same(root.path(), r#"print -r -- "picked=$picked""#);
    assert!(report.contains("picked=real"), "{report}");
}

#[test]
fn dropped_code_takes_its_returns_and_file_references_with_it() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-drop.zsh"),
        "(( $+commands[probe] )) || return\nif has_cmd absent; then\n  dropped_file=${(%):-%x}\n  return 1\nfi\nafter_drop=1\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(bundle.contains(":\n:\nafter_drop=1\n"), "{bundle}");
    assert!(!bundle.contains("dropped_file"), "{bundle}");
    let report = same(root.path(), r#"print -r -- "after=$after_drop""#);
    assert!(report.contains("after=1"), "{report}");
}

#[test]
fn a_return_inside_a_loop_still_leaves_only_its_file() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-loop.zsh"),
        "for word in a b; do\n  [[ $word == a ]] && return\n  looped=$word\ndone\nafter_loop=1\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains("[[ $word == a ]] && { _dot_zsh_return=$?; break 2; }\n"),
        "{bundle}"
    );
    let report = same(
        root.path(),
        r#"print -r -- "looped=${looped-unset} after=${after_loop-unset}""#,
    );
    assert!(report.contains("looped=unset after=unset"), "{report}");
}

const ONCE: &str = "setup_probe() {\n  (( ${+commands[probe]} )) || return 1\n  has_cmd absent && return 1\n  setup_by=probe\n}\nsetup_fallback() {\n  (( $+commands[probe] )) || return 1\n  setup_by=fallback\n}\nsetup_probe || setup_fallback\nunset -f -m 'setup_*'\n() {\n  has_cmd absent && return\n  anonymous=1\n}\n";

#[test]
fn command_tests_in_a_function_run_once_at_startup_are_decided() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-once.zsh"), ONCE).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(!bundle.contains("${+commands[probe]}"), "{bundle}");
    assert!(
        bundle.contains("  (( $+commands[probe] )) || return 1\n  setup_by=fallback\n"),
        "{bundle}"
    );
    let report = same(
        root.path(),
        r#"print -r -- "by=$setup_by left=${(k)functions[(I)setup_*]} anonymous=$anonymous""#,
    );
    assert!(report.contains("by=probe left= anonymous=1"), "{report}");
}

const SUBSHELL: &str = "#!/bin/sh\necho subshell >> \"$PROBE_LOG\"\nprintf 'sub_fn() {\\n  if ((( $# )) && [[ $1 == x ]]); then print -r -- matched; else print -r -- other; fi\\n}\\n'\n";

#[test]
fn folded_code_zsh_reads_as_a_subshell_is_inlined() {
    let root = fixture();
    let config = root.path().join("config.toml");
    let text = fs::read_to_string(&config).unwrap().replace(
        "\"absent --value\"",
        "\"absent --value\", \"subshell --zsh\"",
    );
    fs::write(&config, text).unwrap();
    executable(&root.path().join("bin/subshell"), SUBSHELL);
    fs::write(
        root.path().join("zsh/parts/50-subshell.zsh"),
        "load() {\n  eval \"$(subshell --zsh)\"\n}\nload\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains("if ((( $# )) && [[ $1 == x ]]); then"),
        "{bundle}"
    );
    assert!(!bundle.contains("$(subshell"), "{bundle}");
    let report = same(root.path(), r#"print -r -- "$(sub_fn x) $(sub_fn)""#);
    assert!(report.contains("matched other"), "{report}");
    fs::remove_file(root.path().join("run.log")).unwrap();
    shell(root.path(), true, ":", &[]);
    assert_eq!(log(root.path()), "");
}

const MISREAD: [(&str, &str); 6] = [
    ("51-case.zsh", "x=a\ncase $x in;\n  (a) arm=1 ;;\nesac\n"),
    (
        "52-brace.zsh",
        "a='x(y'\ntypeset -A g=(x 1)\n{\n  brace=1\n  : ${a/\\(/(}\n  : ${g[(#i)x]}\n}\n",
    ),
    ("53-comment.zsh", "typeset -a decl=(\n  # `x'\n  1\n)\n"),
    (
        "54-if.zsh",
        "outer=1\nif true; then\n  inner=1\nif true\nfi\n",
    ),
    ("55-nocorrect.zsh", "nocorrect noglob set -A star *\n"),
    (
        "56-heredoc.zsh",
        "before=1\ncat <<-X >/dev/null\n\tq\n\tX \nmore=1\n",
    ),
];

#[test]
fn files_the_parser_misreads_run_as_zsh_reads_them() {
    let root = fixture();
    for (name, text) in MISREAD {
        fs::write(root.path().join("zsh/parts").join(name), text).unwrap();
    }
    let built = notes(root.path());
    for (name, _) in MISREAD {
        for warning in built.warnings.iter().filter(|note| note.contains(name)) {
            assert!(warning.ends_with("left to runtime"), "{warning}");
        }
    }
    assert!(build(root.path(), &[]).success());
    let report = same(
        root.path(),
        r#"print -r -- "$arm $brace $decl $outer $inner $star $before ${more-unset}""#,
    );
    assert_eq!(report, "1 1 1 1 1 * 1 unset\n");
}

#[test]
fn commands_behind_precommand_modifiers_are_read_as_zsh_runs_them() {
    let root = fixture();
    for (name, text) in [
        ("a/x.zsh", "picked=a\n"),
        ("b/x.zsh", "picked=b\n"),
        (
            "parts/50-modified.zsh",
            "dir=$CONF/a\nbuiltin typeset dir=$CONF/b\nsource $dir/x.zsh\n",
        ),
        (
            "parts/51-return.zsh",
            "before=1\n[[ -n $STOP ]] && builtin return 0\nafter=1\n",
        ),
        ("parts/52-later.zsh", "later=1\n"),
    ] {
        let path = root.path().join("zsh").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let report = r#"print -r -- "$picked $before ${after-unset} ${later-unset}""#;
    for stop in ["", "1"] {
        let sources = shell(root.path(), false, report, &[("STOP", stop)]);
        let bundle = shell(root.path(), true, report, &[("STOP", stop)]);
        assert_eq!(bundle.stdout, sources.stdout);
    }
    let stopped = shell(root.path(), true, report, &[("STOP", "1")]);
    assert_eq!(stopped.stdout, "b 1 unset 1\n");
}

#[test]
fn rm_of_a_file_that_is_not_there_runs_no_process() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-rm.zsh"),
        "command rm -f \"$HOME/stale\"\n",
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(
        bundle.contains(
            "[[ ! -e \"$HOME/stale\" && ! -L \"$HOME/stale\" ]] || command rm -f \"$HOME/stale\""
        ),
        "{bundle}"
    );
    fs::write(root.path().join("stale"), "").unwrap();
    assert!(startup(root.path(), true, &[]).success());
    assert!(!root.path().join("stale").exists());
    assert!(startup(root.path(), true, &[]).success());
}

const GEN: &str =
    "#!/bin/sh\necho gen >> \"$PROBE_LOG\"\nprintf '#compdef gen\\n_gen() { : }\\n'\n";

#[test]
fn a_completion_file_a_job_rewrites_on_each_start_is_written_by_the_build() {
    let root = fixture();
    executable(&root.path().join("bin/gen"), GEN);
    fs::write(
        root.path().join("zsh/parts/50-gen.zsh"),
        "ZSH_CACHE_DIR=\"$HOME/cache\"\n() {\n  gen completion >| \"$ZSH_CACHE_DIR/completions/_gen\"\n} &|\n# trailing comment\n",
    )
    .unwrap();
    let file = root.path().join("cache/completions/_gen");
    assert!(build(root.path(), &[]).success());
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "#compdef gen\n_gen() { : }\n"
    );
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(
        bundle.contains("[[ -f \"$ZSH_CACHE_DIR/completions/_gen\" ]] || {\n() {"),
        "{bundle}"
    );
    let again = build(root.path(), &[]);
    assert!(again.stdout.contains("current"), "{}", again.stdout);
    let built = fs::read_to_string(root.path().join("build.log")).unwrap();
    assert!(built.contains("gen"), "{built}");

    startup(root.path(), true, &[]);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(!log(root.path()).contains("gen"), "{}", log(root.path()));

    fs::remove_file(&file).unwrap();
    startup(root.path(), true, &[]);
    for _ in 0..50 {
        if file.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(log(root.path()).contains("gen"), "{}", log(root.path()));
    assert!(file.exists());
}

const VERSIONED: &str = "() {\n  if ! is-at-least 1.0; then\n    print -r -- '#compdef old' >| \"$ZSH_CACHE_DIR/completions/_gen\"\n  else\n    gen completion >| \"$ZSH_CACHE_DIR/completions/_gen\"\n  fi\n} &|\n";

// what a start prints and what the job it starts leaves, once the job has ended
fn job_outcome(root: &Path, bundle: bool) -> (String, String, bool) {
    let _ = fs::remove_file(root.join("run.log"));
    let ran = shell(root, bundle, "wait", &[]);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let file = fs::read_to_string(root.join("cache/completions/_gen")).unwrap_or_default();
    (ran.stderr, file, log(root).contains("gen"))
}

#[test]
fn a_completion_job_is_run_with_what_the_shell_holds_where_it_stands() {
    let held = "&& ${functions_source[is-at-least]-} == /";
    let missing = "command not found: is-at-least";
    for (before, loaded) in [
        ("", false),
        ("autoload -Uz is-at-least\n", false),
        ("autoload -Uz is-at-least\nis-at-least 1.0\n", true),
    ] {
        let root = fixture();
        executable(&root.path().join("bin/gen"), GEN);
        let part = format!("ZSH_CACHE_DIR=\"$HOME/cache\"\n{before}{VERSIONED}");
        fs::write(root.path().join("zsh/parts/50-gen.zsh"), part).unwrap();
        let built = build(root.path(), &[]);
        assert!(built.success(), "{before}: {built:?}");
        let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
        assert!(bundle.contains(held), "{before}: {bundle}");
        let written = fs::read_to_string(root.path().join("cache/completions/_gen")).unwrap();
        assert_eq!(written, "#compdef gen\n_gen() { : }\n", "{before}");

        let sources = job_outcome(root.path(), false);
        assert_eq!(
            sources.0.contains(missing),
            before.is_empty(),
            "{sources:?}"
        );
        assert_eq!(sources.2, !before.is_empty(), "{sources:?}");
        fs::write(root.path().join("cache/completions/_gen"), &written).unwrap();
        let bundled = job_outcome(root.path(), true);
        assert_eq!(bundled.0, sources.0, "{before}");
        assert_eq!(
            bundled.2,
            !before.is_empty() && !loaded,
            "{before}: {bundled:?}"
        );
        let expected = if before.is_empty() {
            "#compdef old\n"
        } else {
            written.as_str()
        };
        assert_eq!(bundled.1, expected, "{before}");
        assert_eq!(sources.1, expected, "{before}");
    }
}

#[test]
fn a_completion_job_that_prints_is_left_to_runtime() {
    let root = fixture();
    executable(&root.path().join("bin/gen"), GEN);
    let part = "ZSH_CACHE_DIR=\"$HOME/cache\"\n() {\n  print -u2 warned\n  gen completion >| \"$ZSH_CACHE_DIR/completions/_gen\"\n} &|\n";
    let file = root.path().join("zsh/parts/50-gen.zsh");
    fs::write(&file, part).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {}: _gen: job printed: warned; left to runtime\n",
            file.display()
        )
    );
    fs::create_dir_all(root.path().join("cache/completions")).unwrap();
    let sources = job_outcome(root.path(), false);
    let bundled = job_outcome(root.path(), true);
    assert_eq!(bundled, sources);
    assert!(bundled.0.contains("warned") && bundled.2, "{bundled:?}");
}

#[test]
fn a_completion_file_the_build_rewrites_is_compiled_with_its_new_text() {
    let root = fixture();
    executable(&root.path().join("bin/gen"), GEN);
    let file = root.path().join("cache/completions/_gen");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "#compdef gen\n").unwrap();
    fs::write(
        root.path().join("zsh/parts/50-gen.zsh"),
        "ZSH_CACHE_DIR=\"$HOME/cache\"\nsource \"$ZSH_CACHE_DIR/completions/_gen\"\n() {\n  gen completion >| \"$ZSH_CACHE_DIR/completions/_gen\"\n} &|\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "#compdef gen\n_gen() { : }\n"
    );
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(bundle.contains("\n_gen() { : }\n"), "{bundle}");
    let jobs = fs::read_to_string(root.path().join("build.log")).unwrap();
    assert_eq!(jobs.lines().filter(|line| *line == "gen").count(), 1);
    let again = build(root.path(), &[]);
    assert!(again.stdout.contains("current"), "{}", again.stdout);

    let check = "print -r -- gen=$+functions[_gen]";
    let sources = shell(root.path(), false, check, &[]);
    let bundle = shell(root.path(), true, check, &[]);
    assert!(sources.stdout.ends_with("gen=1\n"), "{sources:?}");
    assert_eq!(bundle.stdout, sources.stdout);
}

fn completions_job(name: &str, others: [&str; 2], text: &str) -> String {
    let seen = format!(
        "[[ -e $HOME/started.{} && -e $HOME/started.{} ]]",
        others[0], others[1]
    );
    format!(
        "() {{\n  : >| \"$HOME/started.{name}\"\n  print -r -- {name} >> \"$HOME/jobs.log\"\n  \
         repeat 30; do {seen} && break; sleep 0.1; done\n  \
         {seen} || print -r -- alone >> \"$HOME/jobs.log\"\n  \
         print -rn -- {text} >| \"$ZSH_CACHE_DIR/completions/_{name}\"\n}} &|\n"
    )
}

fn job_lines(root: &Path) -> Vec<String> {
    let mut lines: Vec<String> = fs::read_to_string(root.join("jobs.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    lines.sort();
    lines
}

#[test]
fn completion_jobs_run_beside_one_another_and_each_file_is_written() {
    let root = fixture();
    let jobs = [
        completions_job("env", ["tr", "printf"], "'#compdef env\n'"),
        completions_job("tr", ["env", "printf"], "'#compdef tr\n'"),
        completions_job("printf", ["env", "tr"], "'#compdef printf\n'"),
    ];
    fs::write(
        root.path().join("zsh/parts/50-jobs.zsh"),
        format!("ZSH_CACHE_DIR=\"$HOME/cache\"\n{}", jobs.concat()),
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    for name in ["env", "tr", "printf"] {
        let file = root
            .path()
            .join("cache/completions")
            .join(format!("_{name}"));
        assert_eq!(
            fs::read_to_string(file).unwrap(),
            format!("#compdef {name}\n")
        );
    }
    assert_eq!(job_lines(root.path()), ["env", "printf", "tr"]);
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert_eq!(
        bundle
            .matches("]] || {\n() {\n  : >| \"$HOME/started.")
            .count(),
        3,
        "{bundle}"
    );
    let again = build(root.path(), &[]);
    assert!(again.stdout.contains("  current  "), "{again:?}");
    assert_eq!(job_lines(root.path()), ["env", "printf", "tr"]);
}

#[test]
fn a_completion_job_that_writes_nothing_is_run_again_alone_and_left_to_runtime() {
    let root = fixture();
    let jobs = [
        completions_job("env", ["tr", "false"], "'#compdef env\n'"),
        completions_job("false", ["env", "tr"], "''"),
        completions_job("tr", ["env", "false"], "'#compdef tr\n'"),
    ];
    executable(&root.path().join("bin/gen"), GEN);
    let unkept = "() {\n  gen completion >| \"$ZSH_CACHE_DIR/completions/_gen\"\n} &|\n";
    let part = root.path().join("zsh/parts/50-jobs.zsh");
    fs::write(
        &part,
        format!("ZSH_CACHE_DIR=\"$HOME/cache\"\n{unkept}{}", jobs.concat()),
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {}: _false: job wrote no file; left to runtime\n",
            part.display()
        )
    );
    let written = |name: &str| root.path().join("cache/completions").join(name).exists();
    assert!(written("_env") && written("_tr") && !written("_false"));
    assert!(written("_gen"));
    assert_eq!(job_lines(root.path()), ["env", "false", "false", "tr"]);
    let commands = fs::read_to_string(root.path().join("build.log")).unwrap();
    assert_eq!(commands, "probe\ntool\ngen\n");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert_eq!(
        bundle
            .matches("]] || {\n() {\n  : >| \"$HOME/started.")
            .count(),
        2,
        "{bundle}"
    );
    assert!(
        bundle.contains("\n() {\n  : >| \"$HOME/started.false\""),
        "{bundle}"
    );

    let again = build(root.path(), &[]);
    assert!(again.stdout.contains("  current  "), "{again:?}");
    assert_eq!(again.stderr, built.stderr);
    assert_eq!(job_lines(root.path()).len(), 4);
}

#[test]
fn an_env_file_that_sources_itself_is_compiled_once() {
    let root = fixture();
    let config = root.path().join("config.toml");
    let text = fs::read_to_string(&config).unwrap().replace(
        "env = [\"zsh/env.zsh\"]",
        "env = [\"zsh/env.zsh\", \"zsh/depth.zsh\"]",
    );
    fs::write(&config, text).unwrap();
    fs::write(
        root.path().join("zsh/depth.zsh"),
        "depth+=x\n[[ $depth == x ]] && source \"$CONF/depth.zsh\"\n",
    )
    .unwrap();
    fs::write(
        root.path().join("zsh/parts/50-depth.zsh"),
        "source \"$CONF/depth-$depth.zsh\"\n",
    )
    .unwrap();
    fs::write(root.path().join("zsh/depth-x.zsh"), "seen=once\n").unwrap();
    fs::write(root.path().join("zsh/depth-xx.zsh"), "seen=twice\n").unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(
        bundle.contains("\nseen=twice\n") && !bundle.contains("seen=once"),
        "{bundle}"
    );

    let run = |bundle: bool| {
        let mut command = Bin::new("zsh")
            .args([
                "-fc",
                "source zsh/env.zsh; source zsh/depth.zsh; source zsh/rc.zsh; print -r -- seen=$seen",
            ])
            .current_dir(root.path())
            .env("HOME", root.path())
            .env("PATH", path(root.path()))
            .env("PROBE_LOG", root.path().join("run.log"));
        if !bundle {
            command = command.env("NO_BUNDLE", "1");
        }
        command.run().stdout
    };
    let sources = run(false);
    assert!(sources.ends_with("seen=twice\n"), "{sources}");
    assert_eq!(run(true), sources);
}

#[test]
fn a_definition_on_the_first_line_of_a_file_reports_that_line() {
    let root = fixture();
    let env = root.path().join("zsh/env.zsh");
    let text = fs::read_to_string(&env).unwrap() + "f_env() { : }\nenv_done=1\n";
    fs::write(&env, text).unwrap();
    let rc = root.path().join("zsh/rc.zsh");
    let text = format!("f_first() {{ : }}\n{}", fs::read_to_string(&rc).unwrap());
    fs::write(&rc, text).unwrap();
    fs::write(
        root.path().join("zsh/parts/50-first.zsh"),
        "f_part() { : }\n",
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    let located = build(root.path(), &["where", "f_first", "f_part"]);
    assert!(located.success(), "{located:?}");
    assert_eq!(
        located.stdout,
        format!(
            "f_first  {}:1\nf_part  {}:1\n",
            rc.display(),
            root.path().join("zsh/parts/50-first.zsh").display()
        )
    );
}

#[test]
fn type_and_whence_without_their_helper_run_the_builtins() {
    let root = fixture();
    assert!(build(root.path(), &[]).success());
    let lookup =
        "unfunction _dot_zsh_whence; type f_zero; whence -w f_zero; type nosuch; print status=$?";
    let bundle = shell(root.path(), true, lookup, &[]);
    assert!(bundle.stderr.is_empty(), "{}", bundle.stderr);
    assert!(
        bundle
            .stdout
            .starts_with("f_zero is a shell function from "),
        "{}",
        bundle.stdout
    );
    assert!(
        bundle
            .stdout
            .ends_with("f_zero: function\nnosuch not found\nstatus=1\n"),
        "{}",
        bundle.stdout
    );
}

const SEEN: &str = "#!/bin/sh\nprintf 'seen=\"%s %s %s %s %s %s\"\\n' \"${TOOL_HOME-unset}\" \"${TYPESET-unset}\" \"${PLAIN-unset}\" \"${HIDDEN-unset}\" \"${SECRET-unset}\" \"${LANG-unset}\"\n";

#[test]
fn build_commands_see_what_the_config_exports_and_not_the_callers_session() {
    let root = fixture();
    let config = root.path().join("config.toml");
    let text = fs::read_to_string(&config)
        .unwrap()
        .replace("\"absent --value\"", "\"absent --value\", \"seen\"");
    fs::write(&config, text).unwrap();
    executable(&root.path().join("bin/seen"), SEEN);
    fs::write(
        root.path().join("zsh/parts/50-seen.zsh"),
        "export TOOL_HOME=\"$HOME/tool\"\ntypeset -x TYPESET=1\nPLAIN=1\nexport HIDDEN=1\ntypeset +x HIDDEN\neval \"$(seen)\"\n",
    )
    .unwrap();
    let built = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(&config)
        .home(root.path())
        .env("PATH", path(root.path()))
        .env("SECRET", "1")
        .env("LANG", "C")
        .run();
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let seen = format!(
        "seen=\"{} 1 unset unset unset C\"",
        root.path().join("tool").display()
    );
    let bundle = bundle_text(root.path());
    assert!(bundle.contains(&seen), "{bundle}");
}

fn picks(cases: &[&str]) {
    for case in cases {
        let root = fixture();
        for (name, text) in [
            ("a/x.zsh", "picked=a\n"),
            ("b/x.zsh", "picked=b\n"),
            ("set.zsh", "d=$CONF/b\n"),
            (
                "parts/50-case.zsh",
                &format!("d=$CONF/a\n{case}\nsource $d/x.zsh\n"),
            ),
        ] {
            let path = root.path().join("zsh").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let built = build(root.path(), &[]);
        assert!(built.success(), "{case}: {built:?}");
        let report = same(root.path(), r#"print -r -- "picked=$picked""#);
        assert_eq!(report, "picked=b\n", "{case}");
    }
}

#[test]
fn parameters_statements_assign_are_unknown_after_them() {
    picks(&[
        "eval d=$CONF/b",
        "read -r d <<<\"$CONF/b\"",
        "print -v d \"$CONF/b\"",
        "printf -v d %s \"$CONF/b\"",
        "set -- -b\ngetopts b opt\nd=$CONF/$opt",
        ": ${d::=$CONF/b}",
        "n=1\n: $(( n = 2 ))\n[[ $n == 2 ]] && d=$CONF/b",
        "MATCH=a\n[[ b =~ b ]]\nd=$CONF/$MATCH",
        "print \"$CONF/b\" | read -r d",
        "zstyle :x d \"$CONF/b\"\nzstyle -s :x d d",
        "f() { d=$CONF/b }\nf",
        "f() { read -r d <<<\"$CONF/b\" }\nf",
        "f() { typeset -g \"$1=$CONF/b\" }\nf d",
        "functions[g]='d=$CONF/b'\ng",
        ": /(e:'d=$CONF/b':)",
        "typeset -U list\nlist=(a b a)\nfor x in $list; do d=$CONF/$x; done",
    ]);
}

#[test]
fn options_that_change_how_words_expand_stop_the_build_evaluating_them() {
    for options in [
        "setopt glob_dots sh_word_split",
        "set -4 -y",
        "options[globdots]=on",
    ] {
        let root = fixture();
        for (name, text) in [
            ("opt/.hidden.zsh", "seen+=hidden\n"),
            ("opt/shown.zsh", "seen+=shown\n"),
            (
                "parts/50-options.zsh",
                &format!(
                    "{options}\nfor part in $CONF/opt/*.zsh; do\n  source $part\ndone\nwords=\"one two\"\nfor word in $words; do\n  seen+=$word\ndone\n"
                ),
            ),
        ] {
            let path = root.path().join("zsh").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let built = build(root.path(), &[]);
        assert!(built.success(), "{options}: {built:?}");
        same(root.path(), r#"print -r -- "seen=$seen""#);
    }
}

#[test]
fn code_the_build_cannot_read_leaves_what_it_may_change_unknown() {
    picks(&[
        "source ${SETFILE:-$CONF/set.zsh}",
        "source $CONF/set.zsh && :",
        "if source $CONF/set.zsh; then :; fi",
        "cmd=\"d=$CONF/b\"\n[[ -n $NOPE ]] || eval \"$cmd$NOPE\"",
        "functions[g]=\"d=$CONF/b$NOPE\"\ng",
        "for i in ${=LIST:-1 2}; do\n  source $d/x.zsh\n  d=$CONF/b\ndone",
        "case x in\n  x) source $CONF/set.zsh ;;\nesac",
        "while [[ -z $done ]]; do\n  source $CONF/set.zsh\n  done=1\ndone",
        "{ source $CONF/set.zsh } always { : }",
    ]);
}

// each case leaves `d` known, so the file after it is built in
fn known_after(cases: &[&str]) {
    for case in cases {
        let root = fixture();
        for (name, text) in [
            ("a/x.zsh", "picked=a\n"),
            ("b/x.zsh", "picked=b\n"),
            (
                "parts/50-case.zsh",
                &format!("d=$CONF/a\n{case}\nsource $d/x.zsh\n"),
            ),
        ] {
            let path = root.path().join("zsh").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let built = build(root.path(), &[]);
        assert!(
            built.success() && built.stderr.is_empty(),
            "{case}: {built:?}"
        );
        let report = same(
            root.path(),
            r#"print -r -- "picked=$picked eg=$options[extendedglob]""#,
        );
        assert_eq!(report, "picked=b eg=off\n", "{case}");
        assert!(bundle_text(root.path()).contains("\npicked=b\n"), "{case}");
    }
}

#[test]
fn a_sourced_file_that_returns_leaves_the_status_zsh_gives() {
    let root = fixture();
    for (name, text) in [
        ("ra.zsh", "x=1\nreturn 3\ny=2\n"),
        ("rb.zsh", "false || return\ny=2\n"),
        (
            "rc.zsh.part",
            "v=4\nif [[ -n $v ]]; then\n  return $v\nfi\n",
        ),
        (
            "parts/50-returns.zsh",
            "source $CONF/ra.zsh\nra=$?\nsource $CONF/rb.zsh\nrb=$?\nsource $CONF/rc.zsh.part\nrc=$?\n",
        ),
    ] {
        fs::write(root.path().join("zsh").join(name), text).unwrap();
    }
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(bundle_text(root.path()).contains("_dot_zsh_return=$(( $v ))"));
    let report = same(root.path(), r#"print -r -- "$ra $rb $rc ${y-unset}""#);
    assert_eq!(report, "3 1 4 unset\n");
}

#[test]
fn a_parameter_holding_the_option_table_restores_options_and_nothing_else() {
    known_after(&[
        "saved=\"options=(${(j: :)${(kv)options[@]}})\"\nsetopt extended_glob\neval $saved\nd=$CONF/b",
        "{\n  saved=(${(k)options[(R)off]})\n  setopt extended_glob\n} always {\n  unsetopt $saved\n}\nd=$CONF/b",
    ]);
}

#[test]
fn tests_of_modules_functions_and_chains_are_decided_where_the_build_knows_them() {
    known_after(&[
        "if 'zmodload' 'zsh/parameter' 2>'/dev/null' && (( ${+options} )); then\n  d=$CONF/b\nelse\n  eval \"$NOPE\"\nfi",
        "f() { :; }\nif (( $+functions[f] && ! $+functions[g] )); then\n  d=$CONF/b\nfi",
        "false || false || d=$CONF/b",
        "for dir in /nonexistent $CONF/b $CONF/a; do\n  if [[ -d $dir ]]; then\n    d=$dir\n    break\n  fi\ndone",
        "hooks=(x $CONF/b y)\nhooks=(\"${(@)hooks:#[xy]}\")\nd=$hooks",
    ]);
}

#[test]
fn tests_of_what_zsh_sets_as_it_starts_are_decided_until_startup_changes_it() {
    known_after(&[
        "f() { d=$CONF/b; [ -n \"$ZSH_VERSION\" ] || { d=$CONF/a; return 1 } }\nf",
        "f() { d=$CONF/b; [[ -n $ZSH_VERSION ]] || { d=$CONF/a; return 1 } }\nf",
        "d=$CONF/b\n[[ -z \"${ZSH_VERSION}\" ]] && d=$CONF/a",
        "d=$CONF/b\n[[ \"$(emulate)\" = zsh ]] || d=$CONF/a",
        "x=1\nd=$CONF/b\n[ -z \"$x\" ] && d=$CONF/a",
    ]);
    picks(&[
        "ZSH_VERSION=\n[ -n \"$ZSH_VERSION\" ] || d=$CONF/b",
        "unset ZSH_VERSION\n[[ -n $ZSH_VERSION ]] || d=$CONF/b",
        "eval \"${NOPE:-ZSH_NAME=}\"\n[[ -n $ZSH_NAME ]] || d=$CONF/b",
        "f() { local ZSH_VERSION; [[ -n $ZSH_VERSION ]] || d=$CONF/b }\nf",
        "f() { emulate -L sh; [[ \"$(emulate)\" = zsh ]] || d=$CONF/b }\nf",
        "x=\n[ -n $x ] && d=$CONF/b",
    ]);
}

#[test]
fn values_the_build_computes_decide_the_tests_that_read_them() {
    let otherwise = "then\n  d=$CONF/b\nelse\n  eval \"$NOPE\"\nfi";
    known_after(&[
        &format!("list=(a $CONF/b)\nif (( ${{list[(Ie)$CONF/b]}} )); {otherwise}"),
        &format!("list=(a b)\nif (( ! ${{list[(I)$CONF/b]}} )); {otherwise}"),
        &format!("n=0\nif (( ! ${{n}} )); {otherwise}"),
        &format!("export out=\"$(probe --value)\"\nif [[ $out == 'folded value' ]]; {otherwise}"),
        &format!("out=$(probe --value)\nif [[ $out == 'folded value' ]]; {otherwise}"),
    ]);
}

#[test]
fn values_zsh_may_compute_otherwise_are_left_to_it() {
    let either = "then\n  d=$CONF/a\nelse\n  d=$CONF/b\nfi";
    picks(&[
        &format!(
            "list=(x)\nsetopt ksh_arrays\nif (( ${{list[(Ie)x]}} )); {either}\nunsetopt ksh_arrays"
        ),
        &format!("list=('x*')\nif (( ! ${{list[(I)x*]}} )); {either}"),
        &format!("list=(xy)\nlike='x*'\nif (( ! ${{list[(I)$like]}} )); {either}"),
        &format!("n=00\nif (( ${{n}} )); {either}"),
        &format!(
            "out=\"$(probe --value)$(probe --value)\"\nif [[ $out == 'folded value' ]]; {either}"
        ),
        &format!("typeset -u out=\"$(probe --value)\"\nif [[ $out == 'folded value' ]]; {either}"),
        &format!("typeset -u out='folded value'\nif [[ $out == 'folded value' ]]; {either}"),
    ]);
}

#[test]
fn a_value_arithmetic_reads_as_an_expression_assigns_what_it_names() {
    for case in [
        "e='n=1'\n(( $e ))",
        "e='n=1'\n[[ ${e} -eq 1 ]]",
        "e='n=1'\n: $(( $e ))",
        "e=\"n=${NOPE:-1}\"\n(( $e ))",
    ] {
        let root = fixture();
        for (name, text) in [
            ("n0/x.zsh", "picked=a\n"),
            ("n1/x.zsh", "picked=b\n"),
            (
                "parts/50-value.zsh",
                &format!("n=0\n{case}\nsource $CONF/n$n/x.zsh\n"),
            ),
        ] {
            let path = root.path().join("zsh").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let built = build(root.path(), &[]);
        assert!(built.success(), "{case}: {built:?}");
        let report = same(root.path(), r#"print -r -- "picked=$picked""#);
        assert_eq!(report, "picked=b\n", "{case}");
    }
}

#[test]
fn quotes_rc_quotes_reads_otherwise_are_left_to_zsh() {
    for set in ["setopt rc_quotes", "[[ -n $NOPE ]] && setopt rcquotes", ":"] {
        let root = fixture();
        fs::write(root.path().join("zsh/quoted.zsh"), "quoted='a''b'\n").unwrap();
        fs::write(
            root.path().join("zsh/parts/50-quotes.zsh"),
            format!("{set}\nsource $CONF/quoted.zsh\nunsetopt rc_quotes\n"),
        )
        .unwrap();
        let built = build(root.path(), &[]);
        assert!(built.success(), "{built:?}");
        let report = same(root.path(), r#"print -r -- "$quoted""#);
        let expected = match set {
            "setopt rc_quotes" => "a'b\n",
            _ => "ab\n",
        };
        assert_eq!(report, expected, "{set}");
    }
}

#[test]
fn quoted_precommand_modifiers_still_modify_the_command() {
    for modifier in ["'noglob'", "\\noglob", "\"noglob\""] {
        let root = fixture();
        for (name, text) in [
            ("a/x.zsh", "picked=a\n"),
            ("none/x.zsh", "picked=none\n"),
            (
                "parts/50-noglob.zsh",
                &format!(
                    "picked=none\n{modifier} source $CONF/[a]/x.zsh 2>/dev/null\nsource $CONF/$picked/x.zsh\n"
                ),
            ),
        ] {
            let path = root.path().join("zsh").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let built = build(root.path(), &[]);
        assert!(built.success(), "{built:?}");
        let report = same(root.path(), r#"print -r -- "picked=$picked""#);
        assert_eq!(report, "picked=none\n", "{modifier}");
    }
}

#[test]
fn options_and_command_names_are_read_as_the_words_zsh_passes() {
    known_after(&[
        "'builtin' 'local' '-a' 'names'\nd=$CONF/b",
        "'typeset' '-g' d=$CONF/b",
        "typeset \"-g\" d=$CONF/b",
        "\\typeset -g d=$CONF/b",
        "k=-g\ntypeset $k d=$CONF/b",
    ]);
    picks(&[
        "d=$CONF/b\nf() { d=$CONF/a }\nunset '-f' f\nf 2>/dev/null",
        "d=$CONF/b\nf() { d=$CONF/a }\nk=-f\nunset $k f\nf 2>/dev/null",
        "d=$CONF/b\nf() { d=$CONF/a }\nunfunction \"-m\" 'f*'\nf 2>/dev/null",
        "d=$CONF/b\nf() { d=$CONF/a }\ndisable '-f' f\nf 2>/dev/null",
        "f() { d=$CONF/b }\ndisable -f f\nenable -f f\nf",
        "chpwd() { d=$CONF/a }\nd=$CONF/b\ncd '-q' $CONF",
        "emulate zsh '-c' 'd=$CONF/b'",
        "k=builtin\n$k eval d=$CONF/b",
        "for x in $CONF/b $CONF/a; do\n  d=$x\n  break '1'\ndone",
        "alias '-g' GX=$CONF/b\nset -- GX\nd=$1",
        "'typeset' d=$CONF/{a,b}",
        "e=$CONF/a\ntypeset -a e\nd=$CONF/b$e",
        "f() { typeset -g -- d=$CONF/b }\nf",
        "d=$CONF/b\nf() { d=$CONF/a }\nunset -f -- f\nf 2>/dev/null",
    ]);
}

#[test]
fn an_option_word_the_build_cannot_expand_leaves_the_options_unknown() {
    picks(&[
        "d=$CONF/b\nf() { d=$CONF/a }\nunset \"-${NOPE:-f}\" f\nf 2>/dev/null",
        "d=$CONF/b\nf() { d=$CONF/a }\nunset ${NOPE:--f} f\nf 2>/dev/null",
        "d=$CONF/b\nf() { d=$CONF/a }\nunfunction ${NOPE:-f}\nf 2>/dev/null",
        "typeset ${NOPE:--g} d=$CONF/b",
        "print \"-${NOPE:-v}\" d $CONF/b",
        "printf -${NOPE:-v} d %s $CONF/b",
        "zstyle :x d $CONF/b\nzstyle \"-${NOPE:-s}\" :x d d",
        "emulate zsh -${NOPE:-c} 'd=$CONF/b'",
        "f() { d=$CONF/b }\nunfunction f\nfunctions \"-${NOPE:-u}\" f\nfpath=($CONF/fn $fpath)\nmkdir -p $CONF/fn\nprint 'd=$CONF/b' >$CONF/fn/f\nf",
    ]);
}

#[test]
fn break_and_continue_end_the_pass_of_any_loop() {
    picks(&[
        "while true; do\n  d=$CONF/b\n  break\n  d=$CONF/a\ndone",
        "until false; do\n  d=$CONF/b\n  break\n  d=$CONF/a\ndone",
        "repeat 3; do\n  d=$CONF/b\n  break\n  d=$CONF/a\ndone",
        "n=0\nwhile (( n < 2 )); do\n  (( n++ ))\n  d=$CONF/b\n  continue\n  d=$CONF/a\ndone",
        "n=0\nwhile (( n < 3 )); do\n  (( n++ ))\n  if (( n == 2 )); then\n    d=$CONF/b\n    break\n  fi\n  d=$CONF/a\ndone",
        "for x in $NOPE 1; do\n  d=$CONF/b\n  break\n  d=$CONF/a\ndone",
        "for x in $NOPE 1 2; do\n  d=$CONF/b\n  [[ $x == 1 ]] && continue\n  break\n  d=$CONF/a\ndone",
        "while true; do d=$CONF/b; break; d=$CONF/a; done",
        "for y in 1 2; do\n  for x in $CONF/b $CONF/a; do\n    d=$x\n    break 2\n  done\n  d=$CONF/a\ndone",
        "for y in 1 2; do\n  for x in $CONF/b $CONF/a; do\n    d=$x\n    continue 2\n  done\n  d=$CONF/a\ndone",
        "for y in 1 2; do\n  while true; do\n    d=$CONF/b\n    break 2\n  done\n  d=$CONF/a\ndone",
        "for x in 1 2; do\n  d=$CONF/b\n  break 5\n  d=$CONF/a\ndone",
        "for x in 1 2; do\n  d=$CONF/b\n  break ${NOPE:-1}\n  d=$CONF/a\ndone",
        "leave() { break }\nfor x in 1 2; do\n  d=$CONF/b\n  leave\n  d=$CONF/a\ndone",
        "next() { continue }\nfor x in 1 2; do\n  d=$CONF/b\n  next\n  d=$CONF/a\ndone",
        "for x in 1 2; do\n  () { break }\n  d=$CONF/a\ndone\nd=${d/%a/b}\n[[ $x == 1 ]] || d=$CONF/a",
        "e=$CONF/a\nfor x in 1 2; do\n  { break } always { e=$CONF/b }\ndone\nd=$e",
    ]);
}

#[test]
fn statements_after_a_return_on_its_line_do_not_run() {
    let root = fixture();
    for (name, text) in [
        ("a/x.zsh", "picked=a\n"),
        ("b/x.zsh", "picked=b\n"),
        ("parts/50-return.zsh", "d=$CONF/b; return; d=$CONF/a\n"),
        (
            "parts/51-maybe.zsh",
            "e=$CONF/b; [[ -n $HOME ]] && return; e=$CONF/a\n",
        ),
        (
            "parts/51-unsure.zsh",
            "g=$CONF/b; [[ -d $PWD ]] && return; g=$CONF/a\n",
        ),
        (
            "parts/52-after.zsh",
            "source $d/x.zsh\nfirst=$picked\nsource $e/x.zsh\nsecond=$picked\nsource $g/x.zsh\n",
        ),
    ] {
        let path = root.path().join("zsh").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let report = same(root.path(), r#"print -r -- "$first $second $picked""#);
    assert_eq!(report, "b b b\n");
}

#[test]
fn a_return_the_build_cannot_decide_keeps_what_was_set_before_it() {
    picks(&[
        "f() { [[ -d $PWD ]] && { d=$CONF/b; return 0 }; d=$CONF/a }\nf",
        "f() { d=$CONF/b; [[ -d $PWD ]] && return; d=$CONF/a }\nf",
        "f() { d=$CONF/b; [[ -f $PWD ]] || return 1; d=$CONF/a }\nf",
        "f() {\n  if [[ -d $PWD ]]; then\n    d=$CONF/b\n    return\n  fi\n  d=$CONF/a\n}\nf",
        "f() { d=$CONF/b; for x in 1 2; do [[ -d $PWD ]] && return; done; d=$CONF/a }\nf",
        "g() { [[ -d $PWD ]] && { REPLY=b; return 0 }; return 1 }\nf() { g && d=$CONF/$REPLY }\nf",
        "() { d=$CONF/b; [[ -d $PWD ]] && return; d=$CONF/a }",
    ]);
}

#[test]
fn code_zsh_runs_in_a_subshell_leaves_the_shell_as_it_was() {
    known_after(&[
        "d=$CONF/b\n{ d=x } &\nwait\nd=x | cat\ncoproc { d=x }\n( d=x )\n: $(d=x)\n[[ -n $HOME ]] && d=x | cat",
        "print -r -- x | d=$CONF/b",
    ]);
}

#[test]
fn code_after_which_the_build_knows_nothing_is_named_with_its_reason() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-unknown.zsh"),
        "local_base=$NOPE/x\nif [[ -n $MAYBE ]]; then\n  base=$local_base\nelse\n  base=${OTHER:-x}\nfi\nfor part in $base; do\n  last=$part\ndone\neval \"$last\"\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let place = root.path().join("zsh/parts/50-unknown.zsh");
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {0}: a command or eval the build cannot read may return; left to runtime\n\
             dot-zsh: {0}:10: eval: NOPE, OTHER unknown; nothing known after it\n",
            place.display()
        )
    );
}

#[test]
fn a_name_that_may_be_a_function_is_reported_with_the_statement_that_left_it_so() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-unknown.zsh"),
        "helper() {\n  autoload -Uz $NAMES\n}\nhelper\nseen=1\ntrue\nautoload -Uz other\nother\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let place = root.path().join("zsh/parts/50-unknown.zsh");
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {0}:6: true: may be a function since autoload at {0}:2; nothing known after it\n",
            place.display()
        )
    );
    fs::write(&place, "autoload -Uz other\nother\n").unwrap();
    let built = build(root.path(), &[]);
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {}:2: other: function not read; nothing known after it\n",
            place.display()
        )
    );
}

#[test]
fn the_arguments_of_an_anonymous_function_are_its_positional_parameters() {
    let root = fixture();
    for name in ["one", "two"] {
        let dir = root.path().join("plug").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("load.zsh"), format!("{name}=loaded\n")).unwrap();
    }
    fs::write(
        root.path().join("zsh/parts/50-plug.zsh"),
        "() {\n  source $1/$2/load.zsh\n  count=$#\n} $HOME/plug one\n() {\n  shift\n  source $1/load.zsh\n} skipped $HOME/plug/two\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let part = root.path().join("zsh/parts/50-plug.zsh");
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {}:7: source: 1 unknown; nothing known after it\n",
            part.display()
        )
    );
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains("() {\n{\none=loaded\n}")
            && bundle.contains("  count=$#\n} $HOME/plug one\n")
            && bundle.contains("  shift\n  source $1/load.zsh\n"),
        "{bundle}"
    );
    assert_eq!(
        same(root.path(), "print -r -- $one $two $count"),
        "loaded loaded 2\n"
    );
}

#[test]
fn a_loop_the_build_counts_through_reports_no_knowledge_lost_in_its_text() {
    let root = fixture();
    for (name, next) in [("one", "two"), ("two", "one")] {
        let dir = root.path().join("plug").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("load.zsh"),
            format!("{name}=loaded\nnext={next}\n"),
        )
        .unwrap();
    }
    let part = root.path().join("zsh/parts/50-plug.zsh");
    let counted = "for file in $HOME/plug/*/load.zsh; do\n  [[ -r $file ]] && source $file\ndone\nsource $HOME/plug/$next/load.zsh\n";
    fs::write(&part, counted).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains("  [[ -r $file ]] && source $file\n") && !bundle.contains("plug/$next"),
        "{bundle}"
    );
    assert_eq!(
        same(root.path(), "print -r -- $one $two $next"),
        "loaded loaded two\n"
    );

    fs::write(
        &part,
        counted.replace("done\n", "  source $ELSEWHERE/load.zsh\ndone\n"),
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {}:3: source: ELSEWHERE unknown; nothing known after it\n",
            part.display()
        )
    );
}

#[test]
fn a_loop_over_directories_keeps_the_slash_zsh_ends_each_with() {
    let root = fixture();
    for name in ["one", "two"] {
        let dir = root.path().join("plug").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{name}-load.zsh")), format!("{name}=$0\n")).unwrap();
    }
    fs::write(
        root.path().join("zsh/parts/50-plug.zsh"),
        "() {\n  local dir\n  for dir in $HOME/plug/*/; do\n    source $dir${dir:t}-load.zsh\n    seen+=($dir)\n  done\n}\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let plug = root.path().join("plug");
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains(&format!("dir={}/one/\n", plug.display()))
            && !bundle.contains("source $dir"),
        "{bundle}"
    );
    assert_eq!(
        same(root.path(), "print -rl -- $one $two $seen"),
        format!(
            "{0}/one/one-load.zsh\n{0}/two/two-load.zsh\n{0}/one/\n{0}/two/\n",
            plug.display()
        )
    );
}

const LISTINGS: &str = r#"alias one='echo 1' two="it's"
alias -g G='| cat'
binding=$(bindkey '^I')
typeset saved="$(builtin alias -Lm '[^+]*')"
key() {
  typeset -g REPLY="${${$(builtin bindkey '^I')##* }:-none}"
}
tab() {
  REPLY=$(bindkey '^I')
}
names() {
  REPLY=$(alias -L)
}
gone() {
  REPLY=$(alias gone)
  REPLY+=$?
}
kept() {
  typeset -g REPLY="$(zle -la)" split=($(alias -L)) left="$(alias $1)" bound="$(bindkey -e)"
}
"#;

#[test]
fn a_substitution_that_only_lists_runs_in_the_shell_that_asks() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-listings.zsh"), LISTINGS).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    for made in [
        "binding=${${:-\"$((_dot_zsh_listed(bindkey '^I')))\"}:+\"${_dot_zsh_listing-$(bindkey '^I')}\"}${_dot_zsh_listed_failed:+$( (( 0 )) )}\n",
        "typeset saved=\"${${:-$((_dot_zsh_listed(builtin alias -Lm '[^+]*')))}:+${_dot_zsh_listing-$(builtin alias -Lm '[^+]*')}}\"\n",
        "REPLY=\"${${${${:-$((_dot_zsh_listed(builtin bindkey '^I')))}:+${_dot_zsh_listing-$(builtin bindkey '^I')}}##* }:-none}\"\n",
        "REPLY=\"${${:-$((_dot_zsh_listed(zle -la)))}:+${_dot_zsh_listing-$(zle -la)}}\" split=($(alias -L)) left=\"$(alias $1)\" bound=\"$(bindkey -e)\"\n",
    ] {
        assert!(bundle.contains(made), "{made}\n{bundle}");
    }
    let all = "print -r -- \"$binding|$saved\"; for f in key tab names gone 'kept one'; do ${=f}; print -r -- \"$f: $REPLY\"; done; print -r -- \"$#split $left\"";
    let unloaded = same(
        root.path(),
        &format!("{all}; zmodload -e zsh/zle; print zle=$?"),
    );
    assert!(
        unloaded.starts_with("\"^I\" expand-or-complete|alias -g G='| cat'\nalias one='echo 1'\n")
            && unloaded.contains("\ngone: 1\n")
            && unloaded.ends_with(" one='echo 1'\nzle=1\n"),
        "{unloaded}"
    );
    let loaded = same(root.path(), &format!("zmodload zsh/zle; {all}"));
    assert!(loaded.contains("\nkey: expand-or-complete\n"), "{loaded}");

    let asked = |script: &str| shell(root.path(), true, script, &[]).stdout;
    let where_it_ran = "; print -r -- \"$REPLY ${+_dot_zsh_listing}\"";
    assert_eq!(asked(&format!("gone{where_it_ran}")), "1 1\n");
    let options = "setopt ksh_arrays sh_word_split no_unset err_return glob_subst rc_quotes";
    let listed = same(
        root.path(),
        &format!("{options}; names; print -r -- \"$REPLY\""),
    );
    assert!(listed.starts_with("alias -g G='| cat'\n"), "{listed}");
    assert_eq!(
        asked(&format!("{options}; names; print ${{+_dot_zsh_listing}}")),
        "1\n"
    );
    assert_eq!(
        asked(&format!("zmodload zsh/zle; tab{where_it_ran}")),
        "\"^I\" expand-or-complete 1\n"
    );
    for (otherwise, printed) in [
        ("tab", "\"^I\" expand-or-complete 0\n"),
        (
            "zmodload zsh/zle; bindkey() { print wrapped; builtin bindkey \"$@\" }; tab",
            "wrapped\n\"^I\" expand-or-complete 0\n",
        ),
        (
            "alias -g -- -L=-m; names; REPLY=${REPLY%%$'\\n'*}",
            "-L=-m 0\n",
        ),
        ("alias alias='print -r -- aliased;'; names", "aliased 0\n"),
        ("disable alias; names 2>/dev/null", " 0\n"),
        (
            "TMPPREFIX=/nonexistent/zsh; names; REPLY=${REPLY%%$'\\n'*}",
            "alias -g G='| cat' 0\n",
        ),
    ] {
        assert_eq!(
            same(root.path(), &format!("{otherwise}{where_it_ran}")),
            printed
        );
    }
}

#[test]
fn a_statement_zsh_reads_when_it_runs_keeps_its_listing_as_written() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-listings.zsh"),
        "[[ -n $UNKNOWN ]] && alias wc='wc -c'\ncount() {\n  REPLY=\"$(alias -L)\"\n  wc -l <<<\"$REPLY\"\n}\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains("\\builtin eval '{ count() {\n  REPLY=\"$(alias -L)\"\n"),
        "{bundle}"
    );
    for unknown in ["", "1"] {
        let run = |bundle| shell(root.path(), bundle, "count", &[("UNKNOWN", unknown)]).stdout;
        assert_eq!(run(true), run(false));
    }
}

fn completer(root: &Path, name: &str) {
    let body = format!("#!/bin/sh\nprintf '{name}_completion() {{ print -r -- {name} }}\\n'\n");
    executable(&root.join("tools").join(name), &body);
}

#[test]
fn a_loop_over_a_glob_of_commands_compiles_the_commands_there_at_build_time() {
    let root = fixture();
    fs::create_dir_all(root.path().join("tools/dir")).unwrap();
    completer(root.path(), "alpha");
    executable(&root.path().join("tools/broken"), "#!/bin/sh\nexit 3\n");
    fs::write(
        root.path().join("zsh/parts/50-loop.zsh"),
        "for tool in $HOME/tools/*(N); do\n  cached_eval \"${tool:t}-completion\" \"$tool\" --completions zsh\ndone\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    let tools = root.path().join("tools");
    assert!(!bundle.contains("for tool in"), "{bundle}");
    assert!(bundle.contains("alpha_completion() {"), "{bundle}");
    for left in ["broken", "dir"] {
        let pass = format!("\ntool={}/{left}\n:\n", tools.display());
        assert!(bundle.contains(&pass), "{pass}: {bundle}");
    }
    let report = r#"print -r -- "$(alpha_completion) ${tool:t} ${+functions[beta_completion]}""#;
    assert_eq!(same(root.path(), report), "alpha dir 0\n");

    completer(root.path(), "beta");
    let stale = shell(root.path(), true, report, &[]);
    assert_eq!(stale.stdout, "alpha dir 0\n", "{stale:?}");
    let rebuilt = build(root.path(), &[]);
    assert!(rebuilt.stdout.contains("updated"), "{rebuilt:?}");
    assert_eq!(same(root.path(), report), "alpha dir 1\n");
}

#[test]
fn a_bundle_zsh_cannot_parse_never_replaces_the_one_that_is_there() {
    let root = fixture();
    let part = root.path().join("zsh/parts/50-late.zsh");
    fs::write(&part, "late=first\n").unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let output = root.path().join(".cache/build");
    let kept = |name: &str| fs::read(output.join(name)).unwrap();
    let before = (kept("zshrc.zsh"), kept("zshrc.zsh.zwc"));
    let stamp = fs::metadata(output.join("zshrc.zsh.zwc"))
        .unwrap()
        .modified()
        .unwrap();

    fs::write(&part, "late=second\nbroken=1 &\n").unwrap();
    let failed = build(root.path(), &[]);
    assert!(!failed.success() && failed.stdout.is_empty(), "{failed:?}");
    let bundle = output.join("zshrc.zsh").display().to_string();
    let told = failed.stderr.trim_end();
    assert!(
        told.starts_with(&format!("dot-zsh: {bundle}:"))
            && told.ends_with(": zsh cannot parse the bundle near `&': broken=1 &; not written, the bundle there is as it was"),
        "{failed:?}"
    );
    assert_eq!((kept("zshrc.zsh"), kept("zshrc.zsh.zwc")), before);
    let unchanged = fs::metadata(output.join("zshrc.zsh.zwc"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(unchanged, stamp);
    let left: Vec<String> = fs::read_dir(&output)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with('.'))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    let old = shell(root.path(), true, "print -r -- $late", &[]);
    assert_eq!(old.stdout, "first\n", "{old:?}");
    let dry = build(root.path(), &["--dry-run"]);
    assert!(
        dry.success() && dry.stdout.contains("would update"),
        "{dry:?}"
    );

    fs::write(&part, "late=third\n").unwrap();
    let rebuilt = build(root.path(), &[]);
    assert!(
        rebuilt.success() && rebuilt.stdout.contains("updated"),
        "{rebuilt:?}"
    );
    assert_eq!(same(root.path(), "print -r -- $late"), "third\n");
}

#[test]
fn a_loop_over_files_whose_names_begin_with_a_dot_reads_them() {
    let root = fixture();
    fs::write(root.path().join(".zsh_local"), "local_one=1\n").unwrap();
    fs::write(root.path().join(".zsh_more"), "local_two=$local_one\n").unwrap();
    fs::write(
        root.path().join("zsh/parts/50-dots.zsh"),
        "for file in $HOME/.zsh_*(N); do\n  source $file\ndone\ndotted=($HOME/.zsh_l*)\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(!bundle.contains("for file in"), "{bundle}");
    assert!(bundle.contains("local_two=$local_one"), "{bundle}");
    let report = r#"print -r -- "$local_one $local_two ${dotted:t}""#;
    assert_eq!(same(root.path(), report), "1 1 .zsh_local\n");
}

#[test]
fn a_loop_over_a_pattern_keeps_the_slashes_the_pattern_has() {
    let root = fixture();
    for name in ["one", "two"] {
        let dir = root.path().join("plug").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{name}-load.zsh")), format!("{name}=$0\n")).unwrap();
    }
    fs::write(root.path().join("plug/file"), "").unwrap();
    std::os::unix::fs::symlink("nowhere", root.path().join("plug/dangling")).unwrap();
    fs::create_dir_all(root.path().join("zsh/extra")).unwrap();
    fs::write(root.path().join("zsh/extra/a.zsh"), "extra+=($0)\n").unwrap();
    fs::write(
        root.path().join("zsh/parts/50-plug.zsh"),
        "() {\n  local dir\n  for dir in $HOME/plug/*/; do\n    source $dir${dir:t}-load.zsh\n    seen+=($dir)\n  done\n}\n\
         extra_dir=$CONF/extra/\nfor file in $extra_dir/*.zsh; do\n  source $file\n  short+=(${file#$extra_dir/})\ndone\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let plug = root.path().join("plug");
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains(&format!("dir={}/one/\n", plug.display()))
            && !bundle.contains("source $dir")
            && !bundle.contains("source $file"),
        "{bundle}"
    );
    assert_eq!(
        same(root.path(), "print -rl -- $one $two $seen $short $extra"),
        format!(
            "{0}/one/one-load.zsh\n{0}/two/two-load.zsh\n{0}/one/\n{0}/two/\na.zsh\n{1}/zsh/extra//a.zsh\n",
            plug.display(),
            root.path().display()
        )
    );
}

// whether this system has a locale that puts `a` before `B`, as C does not
fn locales_disagree() -> Option<&'static str> {
    let order = |locale: &str| {
        Bin::new("zsh")
            .args(["-fc", "names=(a B); print -r -- ${(o)names}"])
            .env("LC_ALL", locale)
            .run()
            .stdout
    };
    ["en_US.UTF-8", "en_US.utf8"]
        .into_iter()
        .find(|locale| order(locale) == "a B\n" && order("C") == "B a\n")
}

#[test]
fn a_loop_whose_order_is_the_locales_stays_a_loop_until_the_locale_is_known() {
    let root = fixture();
    fs::create_dir_all(root.path().join("zsh/mixed")).unwrap();
    for name in ["a", "B"] {
        let file = root.path().join(format!("zsh/mixed/{name}.zsh"));
        fs::write(file, format!("order+={name}\n")).unwrap();
    }
    fs::write(
        root.path().join("zsh/parts/50-mixed.zsh"),
        "for file in $CONF/mixed/*.zsh; do\n  source $file\ndone\n",
    )
    .unwrap();
    let report = r#"print -r -- "$order""#;
    let other = locales_disagree();
    let both = |locale: &str| {
        let sources = shell(root.path(), false, report, &[("LC_ALL", locale)]).stdout;
        let bundle = shell(root.path(), true, report, &[("LC_ALL", locale)]).stdout;
        assert_eq!(bundle, sources, "{locale}");
        sources
    };

    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    assert_eq!(
        bundle_text(root.path()).contains("for file in"),
        other.is_some()
    );
    let note = format!(
        "dot-zsh: {}/zsh/mixed/*.zsh(N): the order of these files is the locale's; left to zsh unless LANG, LC_ALL, LC_COLLATE and LC_CTYPE are in ambient\n",
        root.path().display()
    );
    assert_eq!(built.stderr.contains(&note), other.is_some(), "{built:?}");
    assert_eq!(both("C"), "Ba\n");
    if let Some(other) = other {
        assert_eq!(both(other), "aB\n");
    }

    let config = root.path().join("config.toml");
    let named = fs::read_to_string(&config).unwrap().replace(
        "ambient = [",
        "ambient = [\"LANG\", \"LC_ALL\", \"LC_COLLATE\", \"LC_CTYPE\", ",
    );
    fs::write(&config, named).unwrap();
    for (locale, order) in [Some("C"), other]
        .into_iter()
        .flatten()
        .zip(["Ba\n", "aB\n"])
    {
        let built = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
            .arg("--config")
            .arg(&config)
            .home(root.path())
            .env("PATH", path(root.path()))
            .env("PROBE_LOG", root.path().join("build.log"))
            .env("LC_ALL", locale)
            .run();
        assert!(built.success(), "{built:?}");
        assert!(
            !bundle_text(root.path()).contains("for file in"),
            "{locale}"
        );
        assert_eq!(both(locale), order);
    }
}

#[test]
fn a_cached_command_looked_up_on_an_unknown_path_is_named_with_its_reason() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/35-path.zsh"),
        "[[ -n $MAYBE ]] && path=(${path:#$HOME/bin})\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let place = root.path().join("zsh/parts/40-cached.zsh");
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {}:1: cached_eval: PATH unknown; nothing known after it\n",
            place.display()
        )
    );
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains("\ncached_eval tool-completion tool"),
        "{bundle}"
    );
    same(root.path(), REPORT);
}

const SEARCHED: &str = r#"if (( ! ${path[(Ie)$HOME/sbin]} )); then
  export PATH="$HOME/sbin:$PATH"
fi
if (( ! ${path[(Ie)$HOME/sbin]} )); then
  PATH="$HOME/missing:$PATH"
fi
"#;

#[test]
fn a_test_of_where_a_directory_is_on_the_search_path_keeps_the_path_known() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/35-path.zsh"), SEARCHED).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(!bundle.contains("\ncached_eval "), "{bundle}");
    assert!(bundle.contains("tool_completion() {"), "{bundle}");
    assert!(bundle.contains(SEARCHED), "{bundle}");
    let report = same(root.path(), r#"print -r -- "$path[1] $(tool_completion)""#);
    let sbin = root.path().join("sbin");
    assert_eq!(report, format!("{} completed\n", sbin.display()));

    fs::create_dir_all(&sbin).unwrap();
    executable(&sbin.join("tool"), TOOL);
    let built = build(root.path(), &[]);
    let place = root.path().join("zsh/parts/40-cached.zsh");
    assert_eq!(
        built.stderr,
        format!(
            "dot-zsh: {}:1: cached_eval: PATH unknown; nothing known after it\n",
            place.display()
        )
    );
}

#[test]
fn a_chain_sent_to_the_background_runs_all_but_its_last_command_in_the_shell() {
    let root = fixture();
    fs::create_dir_all(root.path().join("late")).unwrap();
    executable(&root.path().join("late/after"), PROBE);
    fs::write(
        root.path().join("zsh/parts/50-chain.zsh"),
        "[[ -n $HOME ]] && path+=($HOME/late) && sleep 0 &!\nhas_cmd after && found=1\nfirst=set && : &!\n[[ -n $first ]] && second=1\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(bundle_text(root.path()).contains("\nfound=1\n"));
    assert_eq!(same(root.path(), "print -r -- $found $second"), "1 1\n");
}

#[test]
fn a_loop_of_cached_commands_is_written_out_until_code_the_build_cannot_read_has_run() {
    let unread = "#!/bin/sh\nprintf 'read -r fn <<<true\\n\"$fn\"\\nunread=1\\n'\n";
    let report = r#"print -r -- "$(plain_completion) ${tool:t} ${unread-unset} ${after-unset}""#;
    for (name, written_out) in [("zeta", true), ("alpha", false)] {
        let root = fixture();
        fs::create_dir_all(root.path().join("tools")).unwrap();
        completer(root.path(), "plain");
        executable(&root.path().join("tools").join(name), unread);
        fs::write(
            root.path().join("zsh/parts/50-loop.zsh"),
            "for tool in $HOME/tools/*(N); do\n  cached_eval \"${tool:t}-completion\" \"$tool\" --completions zsh\ndone\nafter=1\n",
        )
        .unwrap();
        assert!(build(root.path(), &[]).success());
        let bundle = bundle_text(root.path());
        assert_eq!(!bundle.contains("for tool in"), written_out, "{bundle}");
        assert_eq!(bundle.contains("plain_completion() {"), written_out);
        let last = if written_out { "zeta" } else { "plain" };
        assert_eq!(same(root.path(), report), format!("plain {last} 1 1\n"));
    }
}

#[test]
fn a_loop_that_sources_through_what_may_be_a_function_is_not_unrolled() {
    let root = fixture();
    fs::create_dir_all(root.path().join("zsh/loop")).unwrap();
    for name in ["one", "two"] {
        let file = root.path().join(format!("zsh/loop/{name}.zsh"));
        fs::write(file, format!("looped+=({name})\n")).unwrap();
    }
    fs::write(
        root.path().join("zsh/parts/50-loop.zsh"),
        "leave() { break }\n[[ -n $UNKNOWN ]] && source() { \"$UNKNOWN\"; builtin source \"$@\" }\nfor file in $CONF/loop/one.zsh $CONF/loop/two.zsh; do\n  source $file\ndone\nafter_loop=1\n",
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    assert!(bundle_text(root.path()).contains("\nfor file in $CONF/loop/one.zsh"));
    let report = r#"print -r -- "looped=$looped after=${after_loop-unset}""#;
    for (unknown, looped) in [("", "one two"), ("leave", "")] {
        let sources = shell(root.path(), false, report, &[("UNKNOWN", unknown)]);
        let bundle = shell(root.path(), true, report, &[("UNKNOWN", unknown)]);
        assert_eq!(
            sources.stdout,
            format!("looped={looped} after=1\n"),
            "{sources:?}"
        );
        assert_eq!(bundle.stdout, sources.stdout, "{bundle:?}");
    }
}

#[test]
fn a_loop_whose_body_leaves_it_by_a_word_it_computes_is_not_unrolled() {
    let root = fixture();
    fs::create_dir_all(root.path().join("zsh/loop")).unwrap();
    for name in ["one", "two"] {
        let file = root.path().join(format!("zsh/loop/{name}.zsh"));
        fs::write(file, format!("looped+=({name})\n")).unwrap();
    }
    fs::write(
        root.path().join("zsh/parts/50-loop.zsh"),
        "leave=break\nfor file in $CONF/loop/one.zsh $CONF/loop/two.zsh; do\n  source $file\n  $leave\ndone\nafter_loop=1\n",
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    assert!(bundle_text(root.path()).contains("\nfor file in $CONF/loop/one.zsh"));
    let report = r#"print -r -- "looped=$looped after=${after_loop-unset}""#;
    assert_eq!(same(root.path(), report), "looped=one after=1\n");
}

#[test]
fn an_option_whose_name_begins_with_no_is_known_by_that_name() {
    let report = r#"print -r -- "$which""#;
    for switched in [
        "setopt no_nomatch\noptions[nomatch]=on\n",
        "unsetopt nomatch\noptions[nomatch]=on\n",
        "setopt nonomatch\nsetopt nomatch\n",
    ] {
        let root = fixture();
        later_choice(
            root.path(),
            &format!("{switched}: $HOME/nonexistent/*\ndir=$HOME/a\n"),
        );
        assert!(build(root.path(), &[]).success());
        let sources = shell(root.path(), false, report, &[]);
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(sources.stdout, "b\n", "{switched}: {sources:?}");
        assert_eq!(bundle.stdout, sources.stdout, "{switched}");
    }
}

#[test]
fn an_anonymous_function_after_then_else_or_do_and_a_subshell_that_ends_in_an_array_are_compiled() {
    for (text, expected) in [
        (
            "if false; then seen=then; else () { seen=anon }; seen+=after; fi\n",
            "anonafter",
        ),
        ("if true; then () { seen=anon }; fi\n", "anon"),
        (
            "while [[ -z ${seen-} ]]; do () { seen=loop }; done\n",
            "loop",
        ),
        ("(a=(q)); seen=sub\n", "sub"),
    ] {
        let root = fixture();
        fs::write(root.path().join("zsh/parts/50-anon.zsh"), text).unwrap();
        let built = build(root.path(), &[]);
        assert!(built.success() && built.stderr.is_empty(), "{built:?}");
        assert!(bundle_text(root.path()).contains("seen="), "{text}");
        let report = "print -r -- ${seen-unset}";
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(bundle.stdout, format!("{expected}\n"), "{text}");
        assert_eq!(
            bundle.stdout,
            shell(root.path(), false, report, &[]).stdout,
            "{text}"
        );
    }
}

#[test]
fn a_file_that_asks_for_its_frames_or_line_stays_a_source() {
    for (asks, report) in [
        ("top=${funcstack[1]:t}\n", "print -r -- $top"),
        (
            "\nline=$LINENO\nwhere=${funcsourcetrace[1]##*/}\n",
            "print -r -- $line $where",
        ),
        ("print x*(\nafter=1\n", "print -r -- ${after-unset}"),
        ("\nline=${(%):-%i} at=${(%):-%I}\n", "print -r -- $line $at"),
        (
            "\nprint -rP -- '%I %N' | read -r at name\nname=${name:t}\n",
            "print -r -- $at $name",
        ),
        ("\nasked='%i'\nline=${(%)asked}\n", "print -r -- $line"),
    ] {
        let root = fixture();
        let part = root.path().join("zsh/parts/50-asks.zsh");
        fs::write(&part, asks).unwrap();
        let built = build(root.path(), &[]);
        assert!(built.success(), "{built:?}");
        assert!(
            built
                .stderr
                .starts_with(&format!("dot-zsh: {}: a", part.display()))
                && built.stderr.contains("; left to runtime\n"),
            "{built:?}"
        );
        let bundle = bundle_text(root.path());
        assert!(
            !bundle.contains(asks.trim_start().lines().next().unwrap()),
            "{bundle}"
        );
        let sources = shell(root.path(), false, report, &[]);
        assert_eq!(
            shell(root.path(), true, report, &[]).stdout,
            sources.stdout,
            "{asks}"
        );
    }
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-asks.zsh"),
        "asked() { depth=$#funcstack line=$LINENO }\nif [ \"$funcstack[1]\" = \"_asked\" ]; then called=1; fi\nasked\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(bundle_text(root.path()).contains("\nasked() { depth=$#funcstack line=$LINENO }\n"));

    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-asks.zsh"),
        "own=${${(%):-%N}:t} file=${${(%):-%x}:t}\nprintf -v shown '%i' 7\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(bundle_text(root.path()).contains("\nprintf -v shown '%i' 7\n"));
    let report = r#"print -r -- "$own $file $shown""#;
    assert_eq!(same(root.path(), report), "50-asks.zsh 50-asks.zsh 7\n");
}

#[test]
fn a_command_a_function_alias_or_builtin_may_shadow_is_left_to_the_shell() {
    let report = r#"print -r -- "$folded $(tool_completion 2>/dev/null)""#;
    for (shadow, expected) in [
        (
            "probe() { print -r -- from-function }\n",
            "from-function completed\n",
        ),
        (
            "alias probe='print -r -- from-alias'\n",
            "from-alias --value completed\n",
        ),
        (
            "tool() { print -r -- 'tool_completion() { print -r -- wrapped }' }\n",
            "folded value wrapped\n",
        ),
    ] {
        let root = fixture();
        fs::write(root.path().join("zsh/parts/25-shadow.zsh"), shadow).unwrap();
        let built = build(root.path(), &[]);
        assert!(built.success(), "{built:?}");
        assert_eq!(same(root.path(), report), expected, "{shadow}");
    }
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-builtin.zsh"),
        "cached_eval said echo 'said=builtin'\n",
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains("\ncached_eval said echo 'said=builtin'\n"),
        "{bundle}"
    );
    assert_eq!(same(root.path(), "print -r -- $said"), "builtin\n");
}

#[test]
fn a_module_load_stays_in_front_of_the_file_the_build_compiled_behind_it() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/loaded.zsh"),
        "loaded=$modules[zsh/datetime]\n",
    )
    .unwrap();
    fs::write(
        root.path().join("zsh/parts/50-modules.zsh"),
        "zmodload zsh/datetime && source $CONF/loaded.zsh\nzmodload -e zsh/datetime && tested=1\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(bundle.contains("zmodload zsh/datetime && {\n"), "{bundle}");
    assert!(!bundle.contains("source $CONF/loaded.zsh"), "{bundle}");
    assert_eq!(
        same(root.path(), "print -r -- $loaded $tested"),
        "loaded 1\n"
    );
}

#[test]
fn code_that_shows_the_command_table_has_every_lookup_left_to_zsh() {
    let report = r#"print -r -- "$seen|$found|${first:t}|${second-unset}""#;
    for (shown, expected) in [
        (
            "has_cmd probe && seen=${commands[probe]:t}\nsetopt no_hash_list_all\ncheck() { (( $+commands[tool] )) && found=yes || found=no }\ncheck\n",
            "probe|yes||unset\n",
        ),
        (
            "first=$commands[probe]\nunhash probe\nsecond=$commands[probe]\n",
            "||probe|\n",
        ),
        (
            "first=$commands[probe]\nhash probe=/nonexistent/probe\nsecond=${commands[probe]:h:t}\n",
            "||probe|nonexistent\n",
        ),
    ] {
        let root = fixture();
        fs::write(root.path().join("zsh/parts/50-table.zsh"), shown).unwrap();
        let built = build(root.path(), &[]);
        assert!(built.success(), "{built:?}");
        let bundle = bundle_text(root.path());
        assert!(bundle.contains(shown.lines().next().unwrap()), "{bundle}");
        assert!(
            bundle.contains("\n: ${+commands[:]}\n")
                && bundle.contains("has_cmd probe && has_probe=yes"),
            "{bundle}"
        );
        assert_eq!(same(root.path(), report), expected, "{shown}");
    }
}

// Each printable character but the four a double-quoted word reads otherwise,
// a few multibyte ones and a space, in a literal the way the build nests one:
// under every modifier chain and test it leaves around it, in every place a
// word stands, against a parameter that holds the same text.
const NESTED: &str = r#"emulate -R zsh
typeset -a chars ops differ
for code in {33..126}; do chars+=("${(#)code}"); done
chars+=(é ø 日 ' ')
ops=(:A :a :P :h :t :r :e :l :u :A:h :h:A :A:h:h :P:h :a:t :t:r :h:h :A:t:r :-other :+other '')
for c in $chars; do
  [[ $c == (\"|\$|\`|\\) ]] && continue
  v="/tmp/dz${c}x/t${c}l.e${c}t"
  for op in $ops; do
    [[ -n $op ]] && { word="\${\${:-\"$v\"}$op}"; held="\${v$op}" } || { word="\${:-\"$v\"}"; held='$v' }
    for code in 'set -- WORD; out="$#:$*"' 'out="WORD"' 's=WORD; out=$s' 'x=(a WORD b); out="$#x:$x[2]"' \
      '[[ WORD == /tmp/* ]] && out=yes || out=no; [[ -n WORD ]] && out+=set' 'export DZX=WORD; out=$DZX' \
      'typeset y=WORD; out=$y'; do
      out=refused; eval "${code//WORD/$word}" 2>/dev/null; got=$out
      out=refused; eval "${code//WORD/$held}" 2>/dev/null
      [[ $got == "$out" && $out != refused ]] || differ+=("$c$op in $code")
    done
  done
done
print -rl -- $#chars $differ
"#;

#[test]
fn a_literal_nested_in_an_expansion_reads_as_the_text_it_holds() {
    let ran = Bin::new("zsh").args(["-fc", NESTED]).run();
    assert_eq!(ran.stdout, "98\n", "{ran:?}");

    let root = fixture();
    let odd = root.path().join("a-b+c@d,e.f_g");
    fs::create_dir_all(&odd).unwrap();
    executable(&odd.join("o-d+d@t,o.o_l"), PROBE);
    fs::write(
        odd.join("where:it-is.zsh"),
        "here=${${(%):-%x}:A:h} file=\"${${(%):-%x}:t:r}\"\n",
    )
    .unwrap();
    fs::write(
        root.path().join("zsh/parts/50-odd.zsh"),
        "path=($HOME/a-b+c@d,e.f_g $path)\nreal=${commands[o-d+d@t,o.o_l]:A} home=${commands[o-d+d@t,o.o_l]:A:h:t}\n[[ -x ${commands[o-d+d@t,o.o_l]:P} ]] && runs=yes\nlist=(${commands[o-d+d@t,o.o_l]:t} \"${commands[o-d+d@t,o.o_l]:h:t}\")\nsource $HOME/a-b+c@d,e.f_g/where:it-is.zsh\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(
        !bundle.contains("$commands[o-d") && !bundle.contains("%x}:A"),
        "{bundle}"
    );
    let report = same(
        root.path(),
        r#"print -r -- "${real:t} $home $runs $list ${here:t} $file""#,
    );
    assert_eq!(
        report,
        "o-d+d@t,o.o_l a-b+c@d,e.f_g yes o-d+d@t,o.o_l a-b+c@d,e.f_g a-b+c@d,e.f_g where:it-is\n"
    );
}

#[test]
fn the_path_of_a_command_is_written_only_from_a_directory_the_config_put_ahead() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-reads.zsh"),
        "ahead=$commands[probe] started=$commands[ls] counted=$+commands[ls]\npath+=($HOME/late)\nlate=$commands[after] early=$commands[probe]\n",
    )
    .unwrap();
    fs::create_dir_all(root.path().join("late")).unwrap();
    executable(&root.path().join("late/after"), PROBE);
    let built = build(root.path(), &[]);
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let probe = root.path().join("bin/probe");
    let bundle = bundle_text(root.path());
    let written = format!(
        "ahead=${{:-\"{0}\"}} started=$commands[ls] counted=${{:-1}}\npath+=($HOME/late)\nlate=$commands[after] early=${{:-\"{0}\"}}\n",
        probe.display()
    );
    assert!(bundle.contains(&written), "{bundle}");
    let report = r#"print -r -- "$ahead $started $late $early""#;
    for start in ["/bin", "/usr/bin:/bin"] {
        let run = |bundle| shell(root.path(), bundle, report, &[("PATH", start)]).stdout;
        assert_eq!(run(true), run(false), "{start}");
    }
}

#[test]
fn parameters_assigned_while_all_export_is_on_reach_build_commands() {
    for (on, off) in [
        ("setopt all_export", "unsetopt all_export"),
        ("set -a", "set +a"),
        ("[[ -n $MAYBE ]] && setopt all_export", ":"),
    ] {
        let root = fixture();
        let config = root.path().join("config.toml");
        let text = fs::read_to_string(&config)
            .unwrap()
            .replace("\"absent --value\"", "\"absent --value\", \"seen\"");
        fs::write(&config, text).unwrap();
        executable(&root.path().join("bin/seen"), SEEN);
        fs::write(
            root.path().join("zsh/parts/50-seen.zsh"),
            format!("{on}\nPLAIN=1\n{off}\neval \"$(seen)\"\n"),
        )
        .unwrap();
        let built = build(root.path(), &[]);
        let unknown = built
            .stderr
            .ends_with("eval: output unknown; nothing known after it\n");
        assert!(
            built.success() && (built.stderr.is_empty() || (off == ":" && unknown)),
            "{built:?}"
        );
        let bundle = bundle_text(root.path());
        let expected = match off {
            ":" => "50-seen.zsh\nsource \"$part\"\n",
            _ => "seen=\"unset unset 1 unset unset unset\"",
        };
        assert!(bundle.contains(expected), "{on}: {bundle}");
        same(root.path(), r#"print -r -- "$seen""#);
    }
}

#[test]
fn build_commands_find_the_terminal_entry_where_the_terminal_says() {
    let root = fixture();
    let config = root.path().join("config.toml");
    let text = fs::read_to_string(&config)
        .unwrap()
        .replace("\"absent --value\"", "\"absent --value\", \"tput colors\"");
    fs::write(&config, text).unwrap();
    let terminfo = root.path().join("terminfo");
    let entry = root.path().join("dzv.terminfo");
    fs::write(
        &entry,
        "dzv-term|terminal only its own terminfo has,\n\tcolors#77,\n",
    )
    .unwrap();
    let compiled = Bin::new("tic")
        .arg("-o")
        .arg(&terminfo)
        .arg(&entry)
        .env("PATH", "/usr/bin:/bin")
        .run();
    assert!(compiled.success(), "{compiled:?}");
    fs::write(
        root.path().join("zsh/parts/50-colors.zsh"),
        "colors=\"$(tput colors)\"\n",
    )
    .unwrap();
    let built = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(&config)
        .home(root.path())
        .env("PATH", path(root.path()))
        .env("TERM", "dzv-term")
        .env("TERMINFO", &terminfo)
        .run();
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(bundle.contains("=$'77'\n"), "{bundle}");
}

#[test]
fn a_cached_command_that_could_not_finish_is_left_to_run() {
    let root = fixture();
    let config = root.path().join("config.toml");
    let text = fs::read_to_string(&config).unwrap() + "timeout_ms = 1500\n";
    fs::write(&config, text).unwrap();
    executable(
        &root.path().join("bin/slow"),
        "#!/bin/sh\nsleep 30\nprintf 'slow_ready=1\\n'\n",
    );
    executable(&root.path().join("bin/broken"), "#!/bin/sh\nexit 3\n");
    fs::write(
        root.path().join("zsh/parts/50-cached.zsh"),
        "cached_eval broken-init broken\ncached_eval slow-init slow\n",
    )
    .unwrap();
    for _ in 0..2 {
        let built = build(root.path(), &[]);
        assert!(built.success(), "{built:?}");
        let bundle = bundle_text(root.path());
        assert!(bundle.contains("cached_eval slow-init slow\n"), "{bundle}");
        assert!(!bundle.contains("cached_eval broken-init"), "{bundle}");
    }
}

#[test]
fn a_declaration_with_quoted_options_declares_the_names_it_lists() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-quoted.zsh"),
        "'builtin' 'local' '-a' 'quoted_opts'\nquoted_opts+=('aliases')\ntypeset -g quoted_global=$#quoted_opts\n",
    )
    .unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    assert!(
        !built.stderr.contains("nothing known after it"),
        "{built:?}"
    );
    let report = same(
        root.path(),
        r#"print -r -- "global=$quoted_global local=${quoted_opts-unset}""#,
    );
    assert!(report.contains("global=1 local=aliases"), "{report}");
}

const MODULES: &str = r"zmodload zsh/datetime && with_time=1
if zmodload zsh/mathfunc; then
  with_math=1
fi
zmodload zsh/zpty && zmodload zsh/system && with_both=1
zmodload zsh/stat 2>/dev/null || return
";

#[test]
fn a_module_load_the_build_decides_still_loads_the_module() {
    let root = fixture();
    fs::write(root.path().join("zsh/parts/50-modules.zsh"), MODULES).unwrap();
    let built = build(root.path(), &[]);
    assert!(built.success(), "{built:?}");
    let report = same(
        root.path(),
        r#"print -r -- "ran=$with_time$with_math$with_both datetime=${modules[zsh/datetime]-no} mathfunc=${modules[zsh/mathfunc]-no} zpty=${modules[zsh/zpty]-no} system=${modules[zsh/system]-no} stat=${modules[zsh/stat]-no}""#,
    );
    assert!(
        report.contains(
            "ran=111 datetime=loaded mathfunc=loaded zpty=loaded system=loaded stat=loaded"
        ),
        "{report}"
    );
}

const ONE_PATH_ONLY: &[&str] = &[
    "[[ -n $UNKNOWN ]] && choose() { dir=$HOME/a }\n(( $+functions[choose] )) && choose\n",
    "if [[ -n $UNKNOWN ]]; then\n  choose() { dir=$HOME/a }\nfi\nif (( ${+functions[choose]} )); then\n  choose\nfi\n",
    "choose() { dir=$HOME/a }\n[[ -n $UNKNOWN ]] || unfunction choose\n(( $+functions[choose] )) && choose\n",
    "dir=$HOME/b\nchoose() {\n  [[ -z $UNKNOWN ]] && local dir\n  dir=$HOME/a\n}\nchoose\n",
    "dir=$HOME/b\nchoose() {\n  if [[ -n $UNKNOWN ]]; then\n    dir=$HOME/a\n    return\n  fi\n  local dir=$HOME/c\n}\nchoose\n",
];

#[test]
fn what_only_one_path_defines_or_makes_local_is_not_known_where_the_paths_join() {
    let report = r#"print -r -- "$which""#;
    for part in ONE_PATH_ONLY {
        let root = fixture();
        later_choice(root.path(), part);
        assert!(build(root.path(), &[]).success());
        let run = |bundle: bool, unknown: &str| {
            shell(root.path(), bundle, report, &[("UNKNOWN", unknown)]).stdout
        };
        assert_eq!(run(true, ""), run(false, ""), "{part}");
        assert_eq!(run(true, "set"), run(false, "set"), "{part}");
        assert_ne!(run(false, ""), run(false, "set"), "{part}");
    }
}

#[test]
fn an_alias_that_names_a_returning_alias_on_one_path_leaves_only_its_file() {
    let root = fixture();
    let part = "seen=1\nalias inner=return\n[[ -n $seen ]] && alias maybe=inner\n[[ -n $NOPE ]] && alias maybe=true\nmaybe\nmissed=1\n";
    fs::write(root.path().join("zsh/parts/50-hidden.zsh"), part).unwrap();
    fs::write(root.path().join("zsh/parts/60-later.zsh"), "later=1\n").unwrap();
    assert!(build(root.path(), &[]).success());
    let report = r#"print -r -- "seen=$seen missed=${missed-unset} later=${later-unset}""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    assert_eq!(sources.stdout, "seen=1 missed=unset later=1\n");
    assert_eq!(bundle.stdout, sources.stdout);
}

#[test]
fn a_loop_whose_body_calls_a_function_that_leaves_the_loop_is_not_unrolled() {
    for (control, expected) in [
        ("continue", "looped=one three after=1\n"),
        ("break", "looped=one after=1\n"),
    ] {
        let root = fixture();
        let rc = root.path().join("zsh/rc.zsh");
        let text = fs::read_to_string(&rc).unwrap()
            + &format!(
                "leave_at_two() {{ [[ $1 == */two.zsh ]] && {control} }}\n\
                 for file in $CONF/loop/one.zsh $CONF/loop/two.zsh $CONF/loop/three.zsh; do\n  \
                 leave_at_two $file\n  source $file\ndone\nafter_loop=1\n"
            );
        fs::write(&rc, text).unwrap();
        fs::create_dir_all(root.path().join("zsh/loop")).unwrap();
        for name in ["one", "two", "three"] {
            let file = root.path().join(format!("zsh/loop/{name}.zsh"));
            fs::write(file, format!("looped+=({name})\n")).unwrap();
        }
        assert!(build(root.path(), &[]).success());
        let report = r#"print -r -- "looped=$looped after=${after_loop-unset}""#;
        let sources = shell(root.path(), false, report, &[]);
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(sources.stdout, expected, "{control}: {sources:?}");
        assert_eq!(bundle.stdout, sources.stdout, "{control}: {bundle:?}");
    }
}

#[test]
fn a_word_zsh_refuses_in_the_text_of_an_eval_ends_the_eval_only() {
    let root = fixture();
    later_choice(
        root.path(),
        "dir=$HOME/b\neval ': $HOME/nonexistent/*; dir=$HOME/a'\nsource $dir/x.zsh\nfirst=$which\n",
    );
    assert!(build(root.path(), &[]).success());
    let report = r#"print -r -- "$first""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    assert_eq!(sources.stdout, "b\n", "{sources:?}");
    assert_eq!(bundle.stdout, sources.stdout, "{bundle:?}");
}

const REFUSED_NAMES: &[&str] = &[
    "user=~no-such-user-or-directory\n",
    "export editor==no-such-command\n",
    "typeset user=~no-such-user-or-directory\n",
    "[[ -d ~no-such-user-or-directory ]]\n",
    ": ${never_set:-~no-such-user-or-directory}\n",
    "noglob : ~no-such-user-or-directory\n",
    "{ : } > $HOME/nonexistent/*\n",
];

#[test]
fn a_name_zsh_does_not_find_ends_its_file_wherever_zsh_expands_it() {
    let report = r#"print -r -- "$which""#;
    for refused in REFUSED_NAMES {
        let root = fixture();
        later_choice(root.path(), &format!("{refused}dir=$HOME/a\n"));
        assert!(build(root.path(), &[]).success());
        let sources = shell(root.path(), false, report, &[]);
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(sources.stdout, "b\n", "{refused}: {sources:?}");
        assert_eq!(bundle.stdout, sources.stdout, "{refused}");
    }
}

#[test]
fn a_refused_statement_leaves_what_it_assigned_before_the_word() {
    let report = r#"print -r -- "$which""#;
    for refused in [
        "dir=$HOME/b files=($HOME/nonexistent/*)\n",
        ": ${dir::=$HOME/b} $HOME/nonexistent/*\n",
    ] {
        let root = fixture();
        later_choice(root.path(), &format!("dir=$HOME/a\n{refused}dir=$HOME/a\n"));
        assert!(build(root.path(), &[]).success());
        let sources = shell(root.path(), false, report, &[]);
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(sources.stdout, "b\n", "{refused}: {sources:?}");
        assert_eq!(bundle.stdout, sources.stdout, "{refused}");
    }
}

#[test]
fn a_test_of_what_the_search_path_holds_is_not_decided_by_the_path_the_build_ran_with() {
    let root = fixture();
    fs::create_dir_all(root.path().join("zsh/membership")).unwrap();
    fs::write(root.path().join("zsh/membership/late.zsh"), "late_ran=1\n").unwrap();
    fs::write(
        root.path().join("zsh/parts/50-membership.zsh"),
        "added=no\nif (( ! ${path[(I)/usr/bin]} )); then\n  path+=(/usr/bin)\n  added=yes\nfi\n[[ $added == no ]] && source $CONF/membership/late.zsh\n",
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    let report = r#"print -r -- "added=$added late=${late_ran-unset}""#;
    let login = [("PATH", "/bin")];
    let sources = shell(root.path(), false, report, &login);
    let bundle = shell(root.path(), true, report, &login);
    assert_eq!(sources.stdout, "added=yes late=unset\n", "{sources:?}");
    assert_eq!(bundle.stdout, sources.stdout, "{bundle:?}");
}

#[test]
fn a_function_defined_under_a_quoted_or_computed_name_is_one_the_build_knows() {
    let report = r#"print -r -- "$which""#;
    for defined in [
        "name=choose\n$name() { dir=$HOME/a }\nchoose\n",
        "'choose'() { dir=$HOME/a }\nchoose\n",
        "function \"choose\" { dir=$HOME/a }\nchoose\n",
    ] {
        let root = fixture();
        later_choice(root.path(), &format!("dir=$HOME/b\n{defined}"));
        assert!(build(root.path(), &[]).success());
        let sources = shell(root.path(), false, report, &[]);
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(sources.stdout, "a\n", "{defined}: {sources:?}");
        assert_eq!(bundle.stdout, sources.stdout, "{defined}");
    }
}

#[test]
fn a_file_that_asks_how_it_is_being_run_is_answered_as_a_sourced_file() {
    let root = fixture();
    fs::write(
        root.path().join("zsh/parts/50-context.zsh"),
        "[[ $ZSH_EVAL_CONTEXT == *:file ]] && sourced=yes || sourced=no\n",
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    let report = r#"print -r -- "sourced=$sourced""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    assert_eq!(sources.stdout, "sourced=yes\n", "{sources:?}");
    assert_eq!(bundle.stdout, sources.stdout, "{bundle:?}");
}

#[test]
fn a_proxy_variable_the_environment_may_hold_is_not_taken_as_unset() {
    let report = r#"print -r -- "$which""#;
    for name in ["http_proxy", "https_proxy", "no_proxy"] {
        let root = fixture();
        later_choice(
            root.path(),
            &format!("if [[ -n ${name} ]]; then\n  dir=$HOME/a\nfi\n"),
        );
        assert!(build(root.path(), &[]).success(), "{name}");
        for (value, which) in [("http://proxy.example:3128", "a\n"), ("", "b\n")] {
            let sources = shell(root.path(), false, report, &[(name, value)]);
            let bundle = shell(root.path(), true, report, &[(name, value)]);
            assert_eq!(sources.stdout, which, "{name}: {sources:?}");
            assert_eq!(bundle.stdout, sources.stdout, "{name}: {bundle:?}");
        }
    }
}

#[test]
fn a_return_behind_noglob_or_time_and_a_local_made_with_plus_g_are_followed() {
    let report = r#"print -r -- "$which""#;
    for guarded in [
        "choose() { noglob return; dir=$HOME/a }\nchoose\n",
        "choose() { time return; dir=$HOME/a }\nchoose\n",
        "choose() { for pass in 1; do noglob break; dir=$HOME/a; done }\nchoose\n",
        "choose() { typeset +g dir=$HOME/a }\nchoose\n",
    ] {
        let root = fixture();
        later_choice(root.path(), guarded);
        assert!(build(root.path(), &[]).success(), "{guarded}");
        let sources = shell(root.path(), false, report, &[]);
        let bundle = shell(root.path(), true, report, &[]);
        assert_eq!(sources.stdout, "b\n", "{guarded}: {sources:?}");
        assert_eq!(bundle.stdout, sources.stdout, "{guarded}: {bundle:?}");
    }
}

#[test]
fn a_function_named_source_runs_where_the_sources_run_it() {
    let root = fixture();
    fs::create_dir_all(root.path().join("zsh/wrapped")).unwrap();
    fs::write(root.path().join("zsh/wrapped/inner.zsh"), "inner=1\n").unwrap();
    fs::write(
        root.path().join("zsh/parts/50-wrapper.zsh"),
        "source() { wrapped=1; builtin source \"$@\" }\nsource $CONF/wrapped/inner.zsh\nunfunction source\n",
    )
    .unwrap();
    assert!(build(root.path(), &[]).success());
    let report = r#"print -r -- "wrapped=${wrapped-unset} inner=${inner-unset}""#;
    let sources = shell(root.path(), false, report, &[]);
    let bundle = shell(root.path(), true, report, &[]);
    assert_eq!(sources.stdout, "wrapped=1 inner=1\n", "{sources:?}");
    assert_eq!(bundle.stdout, sources.stdout, "{bundle:?}");
}
