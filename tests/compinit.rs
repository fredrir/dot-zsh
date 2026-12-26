#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

mod support;

use support::{Bin, Ran, executable, tree_pairs};

const SECTION: &str = r#"# Check whether the zcompdump file carries the current OMZ metadata lines
_omz_compdump_has_metadata() {
  local -a lines
  [[ -r "$ZSH_COMPDUMP" ]] || return 1
  lines=("${(@f)$(<"$ZSH_COMPDUMP")}")
  (( ${lines[(Ie)$zcompdump_revision]} && ${lines[(Ie)$zcompdump_fpath]} ))
}

# Delete the zcompdump file if OMZ zcompdump metadata changed
zcompdump_refresh=0
if ! _omz_compdump_has_metadata; then
  command rm -f "$ZSH_COMPDUMP"
  zcompdump_refresh=1
fi

if [[ "$ZSH_DISABLE_COMPFIX" != true ]]; then
  source "$ZSH/lib/compfix.zsh"
  # Keep the original search path for the warning because compinit can prune it.
  _omz_compfix_fpath=("${fpath[@]}")
  # Load only from secure directories
  # Reset the flag compinit sets when -i excludes insecure entries
  unset _comp_secure
  compinit -i -d "$ZSH_COMPDUMP"
  # If completion insecurities exist, warn the user
  if [[ "$_comp_secure" == yes ]]; then
    {
      fpath=("${_omz_compfix_fpath[@]}")
      handle_completion_insecurities
    } &|
  fi
  unset _omz_compfix_fpath
else
  # If the user wants it, load from all found directories
  compinit -u -d "$ZSH_COMPDUMP"
fi

# Append zcompdump metadata if missing (compinit may have regenerated the file)
if (( zcompdump_refresh )) || ! _omz_compdump_has_metadata; then
  # Use `tee` in case the $ZSH_COMPDUMP filename is invalid, to silence the error
  # See https://github.com/ohmyzsh/ohmyzsh/commit/dd1a7269#commitcomment-39003489
  tee -a "$ZSH_COMPDUMP" &>/dev/null <<EOF

$zcompdump_revision
$zcompdump_fpath
EOF
fi
unset zcompdump_revision zcompdump_fpath zcompdump_refresh
unset -f _omz_compdump_has_metadata

# zcompile the completion dump file if the .zwc is older or missing.
# Test that first so the lock directory and zrecompile are skipped when it's fresh.
if [[ ! "${ZSH_COMPDUMP}.zwc" -nt "$ZSH_COMPDUMP" ]] \
   && command mkdir "${ZSH_COMPDUMP}.lock" 2>/dev/null; then
  zrecompile -q -p "$ZSH_COMPDUMP"
  command rm -rf "$ZSH_COMPDUMP.zwc.old" "${ZSH_COMPDUMP}.lock"
fi

"#;

const SECURE_BEFORE: &str = r#"  _omz_compfix_fpath=("${fpath[@]}")
  # Load only from secure directories
  # Reset the flag compinit sets when -i excludes insecure entries
  unset _comp_secure
  compinit -i -d "$ZSH_COMPDUMP"
  # If completion insecurities exist, warn the user
  if [[ "$_comp_secure" == yes ]]; then
    {
      fpath=("${_omz_compfix_fpath[@]}")
      handle_completion_insecurities
    } &|
  fi
  unset _omz_compfix_fpath
"#;

const SECURE_BEFORE_14328: &str = r#"  # Load only from secure directories
  # Reset the flag compinit sets when -i excludes insecure entries
  unset _comp_secure
  compinit -i -d "$ZSH_COMPDUMP"
  # If completion insecurities exist, warn the user
  [[ "$_comp_secure" == yes ]] && handle_completion_insecurities &|
"#;

const PREAMBLE: &str = r##"fpath=("$HOME/completions" $fpath)
[[ -n $SECURE ]] && fpath=(${fpath:#*/site-functions})
autoload -U compaudit compinit zrecompile
ZSH="$HOME/omz"
[[ -n $SECURE ]] || ZSH_DISABLE_COMPFIX=true
ZSH_COMPDUMP="$HOME/.zcompdump-test"
zcompdump_revision="#omz revision: ${REVISION:-test}"
zcompdump_fpath="#omz fpath: $fpath"
"##;

fn plain(first: &str, call: &str) -> String {
    format!("fpath=({first} ${{fpath:#*/site-functions}})\nautoload -Uz compinit\n{call}\n")
}

const COMPLETIONS: &str = "\"$HOME/completions\"";

const STATE: &str = r#"source zsh/rc.zsh
() {
  emulate -L zsh
  local name key
  local -a names
  for name in _comps _services _patcomps _postpatcomps _compautos _lastcomp; do
    print -r -- "$name ${(Pt)name}"
    for key in ${(Pok)name}; do
      print -r -- "  ${(q)key} ${(q)${(P)name}[$key]}"
    done
  done
  print -r -- "dump ${(q)_comp_dumpfile} secure ${+_comp_secure} fpath ${(q)fpath}"
  print -r -- "options $_comp_options"
  print -r -- "setup ${(q)_comp_setup}"
  print -r -- "left ${(k)parameters[(I)_dot_zsh_dump*]}"
  names=(${(ok)functions})
  names=(${(M)names:#(_*|comp*|getent)})
  for name in ${names:#(_dot_zsh_|__dz)*}; do
    print -r -- "function $name ${(q)functions[$name]}"
  done
  print -r -- "zstat $+builtins[zstat]"
  zle -lL
  bindkey -L
}
"#;

fn fixture() -> tempfile::TempDir {
    with_omz(&format!("{PREAMBLE}{SECTION}"))
}

fn with_omz(omz: &str) -> tempfile::TempDir {
    let root = tree_pairs(&[
        (
            "config.toml",
            "output = \".cache/build\"\nambient = [\"HOME\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\n",
        ),
        (
            "zsh/rc.zsh",
            "# dot-zsh: omit\nif [[ -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.zsh ]]; then\n  source $HOME/.cache/build/zshrc.zsh\n  return\nfi\nsource \"$HOME/zsh/omz.zsh\"\n",
        ),
        ("zsh/omz.zsh", omz),
        (
            "omz/lib/compfix.zsh",
            "handle_completion_insecurities() { print -r -- insecure >> \"$HOME/insecure.log\" }\n",
        ),
        (
            "completions/_fixturecmd",
            "#compdef fixturecmd\n_message fixture\n",
        ),
    ]);
    settle();
    root
}

fn second() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn settle() {
    let changed = second();
    while second() == changed {
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn build(root: &Path) -> Ran {
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .home(root)
        .run()
}

fn startup(root: &Path, bundle: bool) -> (String, bool) {
    started(root, bundle, &[])
}

fn started(root: &Path, bundle: bool, env: &[(&str, &str)]) -> (String, bool) {
    started_after(root, bundle, env, "")
}

// a start with `first` run before the config is read
fn started_after(root: &Path, bundle: bool, env: &[(&str, &str)], first: &str) -> (String, bool) {
    let script = format!(
        "{first}zmodload zsh/zprof; source zsh/rc.zsh; print -r -- ${{_comps[fixturecmd]}}:${{_comps[newcmd]}}; [[ \"$(zprof)\" != *compaudit* ]] || print audited"
    );
    let ran = shell(root, bundle, env, &script);
    let (comps, audited) = ran.stdout.split_once('\n').unwrap();
    (comps.to_string(), audited.trim() == "audited")
}

fn state(root: &Path, bundle: bool, env: &[(&str, &str)]) -> String {
    shell(root, bundle, env, STATE).stdout
}

fn shell(root: &Path, bundle: bool, env: &[(&str, &str)], script: &str) -> Ran {
    let mut command = Bin::new("zsh")
        .args(["-fc", script])
        .current_dir(root)
        .home(root)
        .envs(env.iter().copied());
    if !bundle {
        command = command.env("NO_BUNDLE", "1");
    }
    let ran = command.run();
    assert!(ran.success(), "{ran:?}");
    ran
}

fn assert_same(loaded: &str, full: &str) {
    let differing: Vec<_> = loaded
        .lines()
        .zip(full.lines())
        .filter(|(loaded, full)| loaded != full)
        .take(3)
        .collect();
    assert!(differing.is_empty(), "{differing:?}");
    assert_eq!(loaded.len(), full.len());
}

fn bundle(root: &Path) -> String {
    fs::read_to_string(root.join(".cache/build/zshrc.zsh")).unwrap()
}

// the guard of a target whose code does not show the table of commands
fn guards(text: &str, args: &str, then: &str) -> bool {
    text.contains(&format!(
        "if _dot_zsh_dump_current '' ''{args}; then\n{then}"
    ))
}

// the call as written and its stamp, with `between` run before the stamp, in the block the
// copy of the shell that writes the stamp hangs off
fn full_path(args: &str, between: &str) -> String {
    format!(
        "{{\ncompinit{args}\n{between}_dot_zsh_dump_stamp\n}} 9> >(exec >/dev/null 2>&1; \
         _dot_zsh_dump_go && {{ {{ _dot_zsh_dump_link && {{ \
         _dot_zsh_dump_full=$(compinit{args} </dev/null >/dev/null; _dot_zsh_dump_state $?); \
         compinit -C{args} </dev/null; _dot_zsh_dump_settle }} }} & \
         _dot_zsh_dump_follows || wait }})\n"
    )
}

const FULL: bool = true;

const LOADED: bool = false;

fn comps(comps: &str, audited: bool) -> (String, bool) {
    (comps.to_string(), audited)
}

fn verifiable(omz_edit: impl Fn(String) -> String) -> tempfile::TempDir {
    let root = fixture();
    let omz = root.path().join("zsh/omz.zsh");
    let text = fs::read_to_string(&omz).unwrap().replace(
        "ZSH_COMPDUMP=\"$HOME/.zcompdump-test\"",
        "[[ -z $ZSH_COMPDUMP ]] && ZSH_COMPDUMP=\"$HOME/.zcompdump-test\"",
    );
    fs::write(&omz, omz_edit(text)).unwrap();
    read_at_login(root.path());
    root
}

// `.zshrc` reads the config, which loads the bundle unless `verify` asks for the sources
fn read_at_login(root: &Path) {
    let rc = root.join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc)
        .unwrap()
        .replace("[[ -z $NO_BUNDLE &&", "[[ -z $NO_BUNDLE$DOT_ZSH_SKIP &&");
    fs::write(&rc, text).unwrap();
    fs::write(root.join(".zshrc"), "source $HOME/zsh/rc.zsh\n").unwrap();
}

fn dot_zsh(root: &Path, args: &[&str]) -> Ran {
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .args(args)
        .home(root)
        .env("PATH", "/usr/bin:/bin")
        .run()
}

fn user_dump(root: &Path) -> [(usize, Option<u8>, std::time::SystemTime); 3] {
    [
        ".zcompdump-test",
        ".zcompdump-test.fpath",
        ".zcompdump-test.zwc",
    ]
    .map(|file| {
        let path = root.join(file);
        let bytes = fs::read(&path).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        (bytes.len(), bytes.last().copied(), modified)
    })
}

const MATCHES: &str = "{\"stale\":[],\"differences\":[]}\n";

#[test]
fn verify_starts_from_a_copy_of_the_users_current_dump_and_reports_its_path() {
    let root = verifiable(|text| text);
    assert!(dot_zsh(root.path(), &[]).success());
    startup(root.path(), true);
    let before = user_dump(root.path());
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
    assert_eq!(user_dump(root.path()), before);

    let rc = root.path().join("zsh/rc.zsh");
    let text =
        fs::read_to_string(&rc).unwrap() + "[[ -n $DOT_ZSH_SKIP ]] && ZSH_COMPDUMP+=.sources\n";
    fs::write(&rc, text).unwrap();
    assert!(dot_zsh(root.path(), &[]).success());
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    let report: serde_json::Value = serde_json::from_str(&verified.stdout)
        .unwrap_or_else(|error| panic!("{error}: {verified:?}"));
    let difference = &report["differences"][0];
    assert_eq!(difference["name"], "ZSH_COMPDUMP", "{report}");
    assert_eq!(
        difference["bundle"],
        root.path().join(".zcompdump-test").to_str().unwrap(),
        "{report}"
    );
    assert_eq!(user_dump(root.path()), before);
}

#[test]
fn each_side_is_compared_on_the_dump_it_settles_itself() {
    let root = verifiable(|text| {
        text.replace(
            "zcompdump_fpath=",
            "[[ -z $DOT_ZSH_SKIP ]] && fpath=(\"$HOME/.cache/build/zshrc.completions\" $fpath)\nzcompdump_fpath=",
        )
    });
    assert!(dot_zsh(root.path(), &[]).success());
    fs::create_dir_all(root.path().join(".cache/build/zshrc.completions")).unwrap();
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");

    startup(root.path(), true);
    let before = user_dump(root.path());
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
    assert_eq!(user_dump(root.path()), before);
}

#[test]
fn a_sources_side_given_the_bundles_dump_writes_its_own_beside_the_bundles_first_start() {
    let starts = |root: &Path| {
        let log = root.join("starts");
        let text = fs::read_to_string(&log).unwrap();
        fs::remove_file(log).unwrap();
        let dirs = |side: &str| -> Vec<String> {
            text.lines()
                .filter_map(|line| line.strip_prefix(side))
                .map(String::from)
                .collect()
        };
        (dirs("bundle "), dirs("sources "))
    };
    let root = verifiable(|text| {
        text.replace(
            "zcompdump_fpath=",
            "[[ -z $DOT_ZSH_SKIP ]] && fpath=(\"$HOME/.cache/build/zshrc.completions\" $fpath)\n\
             print -r -- ${${DOT_ZSH_SKIP:+sources}:-bundle} $ZSH_COMPDUMP:h >>$HOME/starts\nzcompdump_fpath=",
        )
    });
    assert!(dot_zsh(root.path(), &[]).success());
    fs::create_dir_all(root.path().join(".cache/build/zshrc.completions")).unwrap();
    settle();
    startup(root.path(), true);
    starts(root.path());

    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
    let (bundle, sources) = starts(root.path());
    assert_eq!(sources.len(), 2, "{bundle:?} {sources:?}");
    assert!(!bundle.contains(&sources[0]) && bundle.contains(&sources[1]));

    let stamp = root.path().join(".zcompdump-test.fpath");
    let searched = fs::read_to_string(&stamp).unwrap();
    assert!(searched.contains("/zshrc.completions\n"), "{searched}");
    fs::write(
        &stamp,
        searched.replace("/zshrc.completions\n", "/elsewhere\n"),
    )
    .unwrap();
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
    let (bundle, sources) = starts(root.path());
    assert!(
        sources.iter().all(|dir| bundle.contains(dir)),
        "{bundle:?} {sources:?}"
    );
}

#[test]
fn verify_matches_a_call_on_its_own_with_wordcode_and_without() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    read_at_login(root.path());
    assert!(dot_zsh(root.path(), &[]).success());
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
    startup(root.path(), true);
    wordcode(root.path()).unwrap();
    assert_eq!(startup(root.path(), true).1, LOADED);
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
    assert_eq!(startup(root.path(), true).1, LOADED);
}

// `verify` on a config whose shell has started twice, so a stamp stands beside its dump
fn verified_after_two_starts(config: &str) {
    let root = with_omz(config);
    read_at_login(root.path());
    assert!(dot_zsh(root.path(), &[]).success(), "{config}");
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED, "{config}");
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{config}: {verified:?}");
    assert_eq!(startup(root.path(), true).1, LOADED, "{config}");
}

#[test]
fn verify_matches_a_call_with_options_and_one_in_an_arm_or_a_function() {
    verified_after_two_starts(&plain(COMPLETIONS, "compinit -i -d \"$HOME/dump\""));
    verified_after_two_starts(&plain(
        COMPLETIONS,
        "if [[ -n $HOME ]]; then\n  compinit -u\nfi",
    ));
    verified_after_two_starts(&plain(COMPLETIONS, "() {\n  compinit\n}"));
}

#[test]
fn verify_matches_a_call_that_ends_a_chain_or_shares_its_line() {
    verified_after_two_starts(&behind_autoload(" && compinit"));
    verified_after_two_starts(&behind_autoload("; compinit -u"));
    verified_after_two_starts(&behind_autoload(" && compinit -u # once"));
}

#[test]
fn a_config_with_its_own_compaudit_keeps_the_full_compinit() {
    let root = verifiable(|text| {
        text.replace(
            "autoload -U compaudit compinit zrecompile\n",
            "autoload -U compaudit compinit zrecompile\nautoload +X compaudit\nfunctions -c compaudit _audit\ncompaudit() { typeset -g audited=1; _audit \"$@\" }\n",
        )
    });
    assert!(dot_zsh(root.path(), &[]).success());
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
    assert_eq!(startup(root.path(), true).1, FULL);
    assert_eq!(startup(root.path(), true).1, FULL);
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
}

#[test]
fn a_current_dump_is_loaded_without_an_audit() {
    for section in [
        SECTION.to_string(),
        SECTION.replace(SECURE_BEFORE, SECURE_BEFORE_14328),
    ] {
        let root = with_omz(&format!("{PREAMBLE}{section}"));
        let built = build(root.path());
        assert!(built.success(), "{built:?}");
        assert!(!built.stderr.contains("unrecognized"), "{built:?}");
        let text = bundle(root.path());
        assert!(text.contains("compinit -C -u -d"), "{text}");
        assert!(text.contains("compinit -C -i -d"), "{text}");

        assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
        assert!(root.path().join(".zcompdump-test.fpath").is_file());
        assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
        assert_eq!(startup(root.path(), false), comps("_fixturecmd:", FULL));
        assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    }
}

#[test]
fn a_loaded_dump_leaves_what_a_full_compinit_leaves() {
    for (root, env) in [
        (fixture(), &[][..]),
        (fixture(), &[("SECURE", "1")][..]),
        (with_omz(&plain(COMPLETIONS, "compinit")), &[][..]),
        (
            with_omz(&plain(COMPLETIONS, "compinit -i -d $HOME/dump")),
            &[][..],
        ),
    ] {
        assert!(build(root.path()).success());
        assert_eq!(started(root.path(), true, env).1, FULL);
        assert_eq!(started(root.path(), true, env).1, LOADED);
        let loaded = state(root.path(), true, env);
        assert!(loaded.contains("  fixturecmd _fixturecmd\n"), "{loaded}");
        assert!(loaded.contains("\nleft \n"), "{loaded}");
        assert_same(&loaded, &state(root.path(), false, env));
    }
}

#[test]
fn a_new_completion_function_appears_at_the_next_start() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    let new = root.path().join("completions/_newcmd");
    fs::write(&new, "#compdef newcmd\n_message new\n").unwrap();
    settle();
    assert_eq!(
        startup(root.path(), true),
        comps("_fixturecmd:_newcmd", FULL)
    );
    assert_eq!(
        startup(root.path(), true),
        comps("_fixturecmd:_newcmd", LOADED)
    );
    fs::remove_file(new).unwrap();
    settle();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
}

#[test]
fn a_build_removes_a_dump_that_lacks_a_new_function() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    fs::write(
        root.path().join("completions/_newcmd"),
        "#compdef newcmd\n_message new\n",
    )
    .unwrap();

    let rebuilt = build(root.path());
    assert!(
        rebuilt.stdout.contains("completion dump refreshed"),
        "{rebuilt:?}"
    );
    assert!(!root.path().join(".zcompdump-test").exists());
    assert_eq!(startup(root.path(), true).0, "_fixturecmd:_newcmd");
}

const GEN: &str = "#!/bin/sh\nprintf '#compdef gen\\n_gen() { : }\\n'\n";

#[test]
fn a_dry_run_predicts_the_refresh_a_new_generated_completion_makes() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    fs::create_dir_all(root.path().join("bin")).unwrap();
    executable(&root.path().join("bin/gen"), GEN);
    fs::write(
        root.path().join("zsh/gen.zsh"),
        "ZSH_CACHE_DIR=\"$HOME\"\n() {\n  gen completion >| \"$ZSH_CACHE_DIR/completions/_gen\"\n} &|\n",
    )
    .unwrap();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc).unwrap() + "source \"$HOME/zsh/gen.zsh\"\n";
    fs::write(&rc, text).unwrap();
    let build = |args: &[&str]| {
        Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
            .arg("--config")
            .arg(root.path().join("config.toml"))
            .args(args)
            .home(root.path())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.path().join("bin").display()),
            )
            .run()
    };

    let dry = build(&["--dry-run"]);
    assert!(dry.stdout.contains("completion dump refreshed"), "{dry:?}");
    let built = build(&[]);
    assert!(root.path().join("completions/_gen").is_file());
    assert_eq!(built.stdout, dry.stdout.replace("would update", "updated"));
}

#[test]
fn a_dump_two_targets_share_is_refreshed_once_and_predicted_once() {
    let root = fixture();
    let config = root.path().join("config.toml");
    let other = fs::read_to_string(&config).unwrap()
        + "\n[[target]]\nname = \"other\"\nsource = \"zsh/rc.zsh\"\n";
    fs::write(&config, other).unwrap();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    fs::write(
        root.path().join("completions/_newcmd"),
        "#compdef newcmd\n_message new\n",
    )
    .unwrap();

    let dry = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(&config)
        .arg("--dry-run")
        .home(root.path())
        .run();
    assert_eq!(dry.stdout.matches("completion dump refreshed").count(), 1);
    let built = build(root.path());
    assert_eq!(built.stdout, dry.stdout.replace("would update", "updated"));
}

fn stamped_in(dir: &Path) -> PathBuf {
    let stamps: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "fpath")
        })
        .collect();
    assert_eq!(stamps.len(), 1, "{stamps:?}");
    stamps[0].with_extension("")
}

fn known_to_the_build(root: &Path, name: &str) {
    let config = root.join("config.toml");
    let text = fs::read_to_string(&config).unwrap();
    let ambient = format!("ambient = [\"HOME\", \"{name}\"]");
    fs::write(&config, text.replace("ambient = [\"HOME\"]", &ambient)).unwrap();
}

fn refreshes_the_dump_in_cache(root: &Path) {
    fs::create_dir(root.join("cache")).unwrap();
    assert!(build(root).success());
    startup(root, true);
    let dump = stamped_in(&root.join("cache"));
    assert_eq!(startup(root, true), comps("_fixturecmd:", LOADED));
    let kept = build(root);
    assert!(!kept.stdout.contains("refreshed"), "{kept:?}");
    assert!(dump.is_file());

    let new = "#compdef newcmd\n_message new\n";
    fs::write(root.join("completions/_newcmd"), new).unwrap();
    let rebuilt = build(root);
    let refreshed = format!("{}  completion dump refreshed\n", dump.display());
    assert!(rebuilt.stdout.ends_with(&refreshed), "{rebuilt:?}");
    assert!(!dump.exists());
    assert_eq!(startup(root, true).0, "_fixturecmd:_newcmd");
}

#[test]
fn a_build_finds_a_dump_where_the_call_keeps_it_under_a_name_it_knows_in_part() {
    let call = "compinit -d \"$HOME/cache/dump-$ZSH_VERSION\"";
    let root = with_omz(&plain(COMPLETIONS, call));
    refreshes_the_dump_in_cache(root.path());
}

#[test]
fn a_build_finds_the_dump_a_variable_names_once_the_build_knows_the_variable() {
    let call = "[[ -n $DUMP ]] || DUMP=\"$HOME/cache/.zcompdump-$HOST-$ZSH_VERSION\"\ncompinit -i -d $DUMP";
    let root = with_omz(&plain(COMPLETIONS, call));
    known_to_the_build(root.path(), "DUMP");
    refreshes_the_dump_in_cache(root.path());
}

#[test]
fn verify_starts_from_a_copy_of_a_dump_kept_outside_the_startup_directory() {
    let root = verifiable(|text| {
        text.replace("$HOME/.zcompdump-test", "$HOME/cache/dump-$ZSH_VERSION")
            + "[[ -n $DOT_ZSH_SKIP ]] && ZSH_COMPDUMP+=.sources\n"
    });
    known_to_the_build(root.path(), "ZSH_COMPDUMP");
    fs::create_dir(root.path().join("cache")).unwrap();
    assert!(dot_zsh(root.path(), &[]).success());
    startup(root.path(), true);
    let dump = stamped_in(&root.path().join("cache"));
    let before = fs::read(&dump).unwrap();

    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    let report: serde_json::Value = serde_json::from_str(&verified.stdout)
        .unwrap_or_else(|error| panic!("{error}: {verified:?}"));
    let difference = &report["differences"][0];
    assert_eq!(difference["name"], "ZSH_COMPDUMP", "{report}");
    assert_eq!(difference["bundle"], dump.to_str().unwrap(), "{report}");
    assert_eq!(fs::read(&dump).unwrap(), before);
    assert_eq!(stamped_in(&root.path().join("cache")), dump);
}

#[test]
fn a_dump_rebuilt_without_the_bundle_takes_the_full_path() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    let dump = root.path().join(".zcompdump-test");
    let later = fs::metadata(root.path().join(".zcompdump-test.fpath"))
        .unwrap()
        .modified()
        .unwrap()
        + Duration::from_millis(10);
    fs::File::options()
        .write(true)
        .open(&dump)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    settle();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
}

#[test]
fn a_changed_search_path_takes_the_full_path() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    let stamp = root.path().join(".zcompdump-test.fpath");
    let recorded = fs::read_to_string(&stamp).unwrap();
    assert!(recorded.contains("/completions\n"), "{recorded}");
    fs::write(&stamp, recorded.replace("/completions\n", "/elsewhere\n")).unwrap();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
}

// what a plugin's job does at each start: the file is written anew and moved over the old one
fn rewrite(root: &Path, name: &str, text: &str) {
    let staged = root.join("completions/staged");
    fs::write(&staged, text).unwrap();
    fs::rename(staged, root.join("completions").join(name)).unwrap();
}

#[test]
fn a_completion_file_rewritten_under_its_name_keeps_the_dump_loaded() {
    for (root, env) in [
        (with_omz(&plain(COMPLETIONS, "compinit")), &[][..]),
        (fixture(), &[][..]),
        (fixture(), &[("SECURE", "1")][..]),
    ] {
        assert!(build(root.path()).success());
        started(root.path(), true, env);
        assert_eq!(started(root.path(), true, env).1, LOADED);
        rewrite(
            root.path(),
            "_fixturecmd",
            "#compdef fixturecmd\n_message fixture\n",
        );
        settle();
        assert_eq!(
            started(root.path(), true, env),
            comps("_fixturecmd:", LOADED)
        );
        assert_same(
            &state(root.path(), true, env),
            &state(root.path(), false, env),
        );
    }
}

#[test]
fn as_many_completion_files_as_before_is_what_a_full_compinit_accepts_too() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED);
    fs::remove_file(root.path().join("completions/_fixturecmd")).unwrap();
    rewrite(root.path(), "_newcmd", "#compdef newcmd\n_message new\n");
    settle();
    let sources = startup(root.path(), false);
    assert_eq!(sources, comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    assert_same(
        &state(root.path(), true, &[]),
        &state(root.path(), false, &[]),
    );
}

#[test]
fn a_dump_for_another_number_of_files_takes_the_full_path() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED);
    let dump = root.path().join(".zcompdump");
    let written = fs::metadata(&dump).unwrap().modified().unwrap();
    let text = fs::read_to_string(&dump).unwrap();
    let (count, rest) = text.split_once('\t').unwrap();
    fs::write(&dump, format!("{count}0\t{rest}")).unwrap();
    let file = fs::File::options().write(true).open(&dump).unwrap();
    file.set_modified(written).unwrap();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    settle();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
}

#[test]
fn a_search_path_directory_opened_to_others_is_audited_again() {
    let root = fixture();
    assert!(build(root.path()).success());
    let secure = &[("SECURE", "1")][..];
    started(root.path(), true, secure);
    assert_eq!(started(root.path(), true, secure).1, LOADED);
    let completions = root.path().join("completions");
    fs::set_permissions(&completions, fs::Permissions::from_mode(0o777)).unwrap();
    rewrite(
        root.path(),
        "_fixturecmd",
        "#compdef fixturecmd\n_message fixture\n",
    );
    settle();
    assert_eq!(started(root.path(), true, secure).1, FULL);
    assert_eq!(started(root.path(), true, secure).1, FULL);
}

#[test]
fn a_directory_that_appears_takes_the_full_path() {
    let root = with_omz(&plain("\"$HOME/completions\" \"$HOME/later\"", "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    fs::create_dir(root.path().join("later")).unwrap();
    settle();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    fs::remove_dir(root.path().join("later")).unwrap();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
}

#[test]
fn a_link_that_moves_takes_the_full_path() {
    let root = with_omz(&plain("\"$HOME/link\"", "compinit"));
    fs::create_dir(root.path().join("other")).unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(root.path().join("completions"), &link).unwrap();
    settle();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(root.path().join("other"), &link).unwrap();
    assert_eq!(startup(root.path(), true), comps(":", FULL));
}

#[test]
fn a_new_oh_my_zsh_revision_takes_the_full_path() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED);
    let next = &[("REVISION", "next")][..];
    assert_eq!(started(root.path(), true, next).1, FULL);
    let dump = fs::read_to_string(root.path().join(".zcompdump-test")).unwrap();
    assert!(dump.contains("#omz revision: next\n"), "{dump}");
    assert!(!dump.contains("#omz revision: test\n"), "{dump}");
    assert_eq!(started(root.path(), true, next).1, LOADED);
}

#[test]
fn the_audit_asked_for_is_run_before_it_is_skipped() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED);
    let secure = &[("SECURE", "1")][..];
    assert_eq!(started(root.path(), true, secure).1, FULL);
    assert_eq!(started(root.path(), true, secure).1, LOADED);
    assert_eq!(startup(root.path(), true).1, FULL);
}

#[test]
fn a_parent_directory_opened_to_others_is_audited_again() {
    let root = fixture();
    assert!(build(root.path()).success());
    let secure = &[("SECURE", "1")][..];
    started(root.path(), true, secure);
    assert_eq!(started(root.path(), true, secure).1, LOADED);
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(started(root.path(), true, secure).1, FULL);
    assert_eq!(started(root.path(), true, secure).1, FULL);
}

#[test]
fn a_search_path_the_stamp_cannot_name_is_audited_at_every_start() {
    let root = with_omz(&plain("completions", "compinit"));
    assert!(build(root.path()).success());
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert!(!root.path().join(".zcompdump.fpath").exists());
}

#[test]
fn a_dump_the_full_compinit_rejects_and_does_not_replace_is_not_stamped() {
    let root = with_omz(&plain(COMPLETIONS, "compdump() { : }\ncompinit"));
    fs::write(
        root.path().join(".zcompdump"),
        "#files: 0\tversion: 5.9\n_comps[stalecmd]=_stale\n",
    )
    .unwrap();
    assert!(build(root.path()).success());
    assert!(bundle(root.path()).contains("compinit -C "));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert!(root.path().join(".zcompdump").is_file());
    assert!(!root.path().join(".zcompdump.fpath").exists());
}

#[test]
fn a_compinit_call_on_its_own_is_guarded() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(!built.stderr.contains("unrecognized"), "{built:?}");
    let text = bundle(root.path());
    assert!(guards(&text, "", "compinit -C \"$"), "{text}");
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert!(root.path().join(".zcompdump.fpath").is_file());
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    fs::write(
        root.path().join("completions/_newcmd"),
        "#compdef newcmd\n_message new\n",
    )
    .unwrap();
    settle();
    assert_eq!(
        startup(root.path(), true),
        comps("_fixturecmd:_newcmd", FULL)
    );
    assert_eq!(
        startup(root.path(), true),
        comps("_fixturecmd:_newcmd", LOADED)
    );
}

const OWN_PATH: &str = "path=(\"$HOME/bin\")\ncompinit";

const TABLE: &str =
    "source zsh/rc.zsh; table=(${(f)\"$(builtin hash)\"}); print -r -- $#table $+functions[getent]";

// a search path of the config's own that holds what `compdump` runs, and `getent` when asked
fn own_path(getent: bool) -> tempfile::TempDir {
    let root = with_omz(&plain(COMPLETIONS, OWN_PATH));
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let mv = ["/bin/mv", "/usr/bin/mv"]
        .into_iter()
        .find(|mv| Path::new(mv).exists())
        .unwrap();
    std::os::unix::fs::symlink(mv, bin.join("mv")).unwrap();
    if getent {
        executable(&bin.join("getent"), "#!/bin/sh\n");
    }
    root
}

fn table(root: &Path, bundle: bool) -> String {
    shell(root, bundle, &[], TABLE).stdout
}

#[test]
fn a_loaded_dump_does_not_fill_the_command_table_the_audit_may_fill() {
    for getent in [false, true] {
        let root = own_path(getent);
        assert!(build(root.path()).success());
        let text = bundle(root.path());
        assert!(guards(&text, "", "compinit -C \"$"), "{text}");
        startup(root.path(), true);
        assert_eq!(startup(root.path(), true).1, LOADED);
        let sources = table(root.path(), false);
        let defined = sources.trim_end().rsplit_once(' ').unwrap().1;
        assert_eq!(table(root.path(), true), format!("0 {defined}\n"));
        assert_same(
            &state(root.path(), true, &[]),
            &state(root.path(), false, &[]),
        );
    }
}

const SHOWN: &str = "path=(\"$HOME/bin\" $MORE)\ncompinit\nunhash nosuchcommand 2>/dev/null";

#[test]
fn a_target_that_shows_the_command_table_gets_the_table_the_audit_leaves() {
    for getent in [false, true] {
        let root = own_path(getent);
        fs::write(root.path().join("zsh/omz.zsh"), plain(COMPLETIONS, SHOWN)).unwrap();
        assert!(build(root.path()).success());
        let text = bundle(root.path());
        assert!(
            text.contains("if _dot_zsh_dump_current '' 1; then\n"),
            "{text}"
        );
        startup(root.path(), true);
        assert_eq!(startup(root.path(), true).1, LOADED);
        assert_eq!(table(root.path(), true), table(root.path(), false));
        assert_same(
            &state(root.path(), true, &[]),
            &state(root.path(), false, &[]),
        );
    }
}

#[test]
fn a_stamp_of_a_target_that_shows_the_command_table_is_for_one_search_path() {
    let root = own_path(false);
    fs::write(root.path().join("zsh/omz.zsh"), plain(COMPLETIONS, SHOWN)).unwrap();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED);
    let other = [("MORE", "/nowhere")];
    assert_eq!(started(root.path(), true, &other).1, FULL);
    assert_eq!(started(root.path(), true, &other).1, LOADED);
    assert_eq!(startup(root.path(), true).1, FULL);
}

// zsh's own audit with `first` run in front of it, in the directory `compinit` finds it in first
fn audits(first: &str) -> tempfile::TempDir {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    let shipped = Bin::new("zsh")
        .args([
            "-fc",
            "autoload -Uz +X compaudit; print -rn -- $functions_source[compaudit]",
        ])
        .run()
        .stdout;
    let audit = fs::read_to_string(&shipped).unwrap();
    fs::write(
        root.path().join("completions/compaudit"),
        format!("{first}\n{audit}"),
    )
    .unwrap();
    settle();
    root
}

const LEFT: &str = "source zsh/rc.zsh
() {
  emulate -L zsh
  local name
  for name in _audit_helper _audit_other compaudit compinit; do
    print -r -- $name ${(q)functions[$name]-none}
  done
  for name in audit_left audit_list audit_table AUDIT_SEEN audit_count audit_fixed audit_hidden; do
    print -r -- $name ${(Pt)name-none} ${(Pqkv)name-none}
  done
  print -r -- ${modules[zsh/datetime]-none} ${builtins[strftime]-none} ${aliases[audit_alias]-none}
  print -r -- ${(M)${(f)\"$(env)\"}:#AUDIT*}
}
";

fn left(root: &Path, bundle: bool) -> String {
    shell(root, bundle, &[], LEFT).stdout
}

const HELPER: &str = "_audit_helper() {
  if (( $+commands[getent] || $+functions[getent] )); then
    getent group \"$1\"
  elif [[ $1 = <-> ]]; then
    grep \"^[^:]*:[^:]*:${1}:\" /etc/group
  fi
}";

const OTHER: &str = "_audit_other() { print -r -- 'a b' \"$@\"$'\\t'; }";

// what a loaded dump leaves is what the audit left where it ran, whatever that is
fn left_by_a_loaded_dump(first: &str, holds: &[&str]) {
    let root = audits(first);
    assert!(build(root.path()).success());
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    let loaded = left(root.path(), true);
    for line in holds {
        assert!(loaded.contains(line), "{line}: {loaded}");
    }
    assert_eq!(loaded, left(root.path(), false));
    assert_same(
        &state(root.path(), true, &[]),
        &state(root.path(), false, &[]),
    );
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
}

#[test]
fn a_function_the_audit_leaves_is_left_by_a_loaded_dump() {
    left_by_a_loaded_dump(HELPER, &["_audit_helper $'\\t'if", "_audit_other none\n"]);
}

#[test]
fn two_functions_the_audit_leaves_are_left_by_a_loaded_dump() {
    left_by_a_loaded_dump(
        &format!("{HELPER}\n{OTHER}"),
        &["_audit_helper $'\\t'if", "_audit_other $'\\t'print"],
    );
}

#[test]
fn parameters_the_audit_leaves_are_left_by_a_loaded_dump() {
    left_by_a_loaded_dump(
        "typeset -g audit_left='kept here'\n\
         typeset -ga audit_list=(one 'two words' '')\n\
         typeset -gA audit_table=(key value 'a b' '')\n\
         typeset -gx AUDIT_SEEN=1\n\
         typeset -gi audit_count=3\n\
         typeset -gr audit_fixed=$'two\\nlines'",
        &[
            "audit_left scalar kept\\ here\n",
            "audit_list array one two\\ words ''\n",
            "audit_table association ",
            "AUDIT_SEEN scalar-export 1\n",
            "audit_count integer 3\n",
            "audit_fixed scalar-readonly two$'\\n'lines\n",
            "\nAUDIT_SEEN=1\n",
        ],
    );
}

#[test]
fn a_module_the_audit_loads_is_loaded_by_a_loaded_dump() {
    left_by_a_loaded_dump(
        "zmodload -F zsh/datetime b:strftime",
        &["\nloaded defined none\n"],
    );
}

// the listings a stamp is made from are taken at different times, and by different processes
#[test]
fn what_a_shell_holds_is_listed_the_same_a_second_later_and_in_a_copy() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    let script = "source zsh/rc.zsh
_dot_zsh_dump_first=$(_dot_zsh_dump_state 0)
sleep 1.1
: $RANDOM
_dot_zsh_dump_later=$(: $(:); _dot_zsh_dump_state 0)
[[ -n $_dot_zsh_dump_first && $_dot_zsh_dump_first == $_dot_zsh_dump_later ]] && print same";
    assert_eq!(shell(root.path(), true, &[], script).stdout, "same\n");
}

#[test]
fn a_function_the_audit_marks_for_autoload_is_marked_by_a_loaded_dump() {
    left_by_a_loaded_dump(
        "autoload -Uz _audit_helper\nautoload -U _audit_other",
        &[
            "_audit_helper builtin\\ autoload\\ -XU",
            "_audit_other builtin\\ autoload\\ -XU",
        ],
    );
}

#[test]
fn an_audit_that_leaves_what_the_bundle_cannot_give_back_is_run_at_every_start() {
    for first in [
        "alias audit_alias=true",
        "zstyle ':audit' seen yes",
        "typeset -gH audit_hidden=kept",
        "_audit_helper() { : }; functions -t _audit_helper",
    ] {
        let root = audits(first);
        assert!(build(root.path()).success());
        assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
        assert_eq!(
            startup(root.path(), true),
            comps("_fixturecmd:", FULL),
            "{first}"
        );
        assert!(!root.path().join(".zcompdump.fpath").exists(), "{first}");
        assert_eq!(stamps(root.path(), ".zcompdump"), 0, "{first}");
        assert_eq!(left(root.path(), true), left(root.path(), false));
        assert_same(
            &state(root.path(), true, &[]),
            &state(root.path(), false, &[]),
        );
    }
}

#[test]
fn verify_matches_an_audit_that_leaves_functions_and_parameters() {
    let root = audits(&format!("{HELPER}\n{OTHER}\ntypeset -g audit_left=kept"));
    read_at_login(root.path());
    assert!(dot_zsh(root.path(), &[]).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED);
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
    assert_eq!(startup(root.path(), true).1, LOADED);
}

// the names that go with a dump's stamp: the stamp, the dump's second name, its wordcode
fn stamps(root: &Path, dump: &str) -> usize {
    let entries = fs::read_dir(root).unwrap().flatten();
    entries
        .filter(|entry| {
            let name = entry.file_name();
            name.to_string_lossy().starts_with(&format!("{dump}.fpath"))
        })
        .count()
}

// the dump's wordcode, once the shell that stamped the dump has compiled it
fn wordcode(root: &Path) -> Option<std::path::PathBuf> {
    wordcode_within(root, 200)
}

fn wordcode_within(root: &Path, tries: usize) -> Option<std::path::PathBuf> {
    for _ in 0..tries {
        let found = fs::read_dir(root).unwrap().flatten().find(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with(".zcompdump.fpath.") && name.ends_with(".zwc") && !name.contains("new")
        });
        if let Some(entry) = found {
            return Some(entry.path());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    None
}

const MARKED: &str = "source zsh/rc.zsh; print -r -- ${_comps[markedcmd]-none} $_comp_dumpfile";

// the dump's text is given a line its wordcode lacks, with the time it had: what a shell loads shows which it read
fn mark(dump: &Path) {
    let written = fs::metadata(dump).unwrap().modified().unwrap();
    let text = fs::read_to_string(dump).unwrap();
    let mut file = fs::File::options().append(true).open(dump).unwrap();
    std::io::Write::write_all(&mut file, b"_comps[markedcmd]=_marked\n").unwrap();
    file.set_modified(written).unwrap();
    assert!(!text.contains("markedcmd"));
}

fn marked(root: &Path, bundle: bool) -> String {
    shell(root, bundle, &[], MARKED).stdout
}

#[test]
fn a_loaded_dump_runs_from_wordcode_of_its_own() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    let code = wordcode(root.path()).unwrap();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    assert_same(
        &state(root.path(), true, &[]),
        &state(root.path(), false, &[]),
    );
    let dump = root.path().join(".zcompdump");
    mark(&dump);
    assert_eq!(
        marked(root.path(), true),
        format!("none {}\n", dump.display())
    );
    assert_eq!(
        marked(root.path(), false),
        format!("_marked {}\n", dump.display())
    );
    assert!(!root.path().join(".zcompdump.zwc").exists());
    assert!(code.with_extension("").is_file());
}

#[test]
fn wordcode_is_left_alone_while_an_alias_could_change_what_the_dump_text_runs() {
    for alias in ["alias zle=zle", "alias -g complete-word=complete-word"] {
        let root = with_omz(&plain(COMPLETIONS, &format!("{alias}\ncompinit")));
        assert!(build(root.path()).success());
        startup(root.path(), true);
        wordcode(root.path()).unwrap();
        assert_eq!(startup(root.path(), true).1, LOADED, "{alias}");
        let dump = root.path().join(".zcompdump");
        mark(&dump);
        assert_eq!(
            marked(root.path(), true),
            format!("_marked {}\n", dump.display()),
            "{alias}"
        );
    }
}

// another shell's dump, written before `written` and moved into place now
fn moved_into_place(dump: &Path, text: &str, written: SystemTime) {
    let staged = dump.with_extension("staged");
    fs::write(&staged, text).unwrap();
    let file = fs::File::options().write(true).open(&staged).unwrap();
    file.set_modified(written).unwrap();
    fs::rename(&staged, dump).unwrap();
}

// the full path of a call on its own in steps, with a dump moved into place before the stamp
fn between() -> String {
    format!(
        "source zsh/rc.zsh
zmodload -F zsh/files b:zf_mv b:zf_rm
zf_rm -f $HOME/.zcompdump.fpath*(N)
_dot_zsh_dump_current '' ''
print -r -- guard=$?
{}",
        full_path("", "zf_mv -f $HOME/other.dump $HOME/.zcompdump\n")
    )
}

#[test]
fn a_dump_another_shell_moves_into_place_before_the_stamp_is_not_stamped() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    wordcode(root.path()).unwrap();
    let dump = root.path().join(".zcompdump");
    let text = fs::read_to_string(&dump).unwrap();
    let (count, rest) = text.split_once('\t').unwrap();
    fs::write(root.path().join("other.dump"), format!("{count}0\t{rest}")).unwrap();
    let ran = shell(root.path(), true, &[], &between());
    assert_eq!(ran.stdout, "guard=1\n", "{ran:?}");
    assert_eq!(stamps(root.path(), ".zcompdump"), 0);
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    settle();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
}

#[test]
fn a_dump_another_shell_moves_into_place_after_the_stamp_is_not_loaded() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED);
    let dump = root.path().join(".zcompdump");
    let written = fs::metadata(&dump).unwrap().modified().unwrap();
    let text = fs::read_to_string(&dump).unwrap();
    moved_into_place(
        &dump,
        &format!("{text}_comps[markedcmd]=_marked\n"),
        written,
    );
    assert_eq!(startup(root.path(), true).1, FULL);
    settle();
    assert_eq!(startup(root.path(), true).1, LOADED);
    assert_same(
        &state(root.path(), true, &[]),
        &state(root.path(), false, &[]),
    );
}

#[test]
fn a_dump_moved_into_place_with_the_same_text_stays_loaded() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    let dump = root.path().join(".zcompdump");
    let text = fs::read_to_string(&dump).unwrap();
    moved_into_place(&dump, &text, SystemTime::now());
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    assert_same(
        &state(root.path(), true, &[]),
        &state(root.path(), false, &[]),
    );
}

#[test]
fn a_dump_without_the_lines_oh_my_zsh_looks_for_is_not_loaded() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED);
    let dump = root.path().join(".zcompdump-test");
    let written = fs::metadata(&dump).unwrap().modified().unwrap();
    let text = fs::read_to_string(&dump).unwrap();
    let other = text.replace("#omz revision: test", "#omz revision: other");
    assert_ne!(other, text);
    moved_into_place(&dump, &other, written);
    assert_eq!(startup(root.path(), true).1, FULL);
    let text = fs::read_to_string(&dump).unwrap();
    assert!(text.contains("#omz revision: test\n"), "{text}");
    assert!(!text.contains("#omz revision: other\n"), "{text}");
    assert_eq!(startup(root.path(), true).1, LOADED);
}

// the full path of oh-my-zsh's section in steps, with `@BETWEEN@` run before the stamp
fn held(between: &str) -> String {
    format!(
        "source zsh/rc.zsh
zmodload -F zsh/files b:zf_mv b:zf_rm
zf_rm -f $ZSH_COMPDUMP.fpath*(N)
lines=\"#omz revision: test\"$'\\n'\"#omz fpath: $fpath\"
_dot_zsh_dump_current $lines '' -u -d $ZSH_COMPDUMP
print -r -- guard=$?
{}",
        full_path(" -u -d $ZSH_COMPDUMP", &format!("{between}\n"))
    )
}

#[test]
fn a_dump_without_the_lines_asked_for_is_not_stamped() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    let dump = root.path().join(".zcompdump-test");
    let text = fs::read_to_string(&dump).unwrap();
    assert!(
        text.contains("\n#omz revision: test\n#omz fpath: "),
        "{text}"
    );
    let kept = shell(root.path(), true, &[], &held(":"));
    assert_eq!(kept.stdout, "guard=1\n", "{kept:?}");
    assert_eq!(stamps(root.path(), ".zcompdump-test"), 2);
    let without = text.replace("#omz revision: test", "#omz revision: gone");
    fs::write(root.path().join("other.dump"), without).unwrap();
    let moved = "zf_mv -f $HOME/other.dump $ZSH_COMPDUMP";
    let ran = shell(root.path(), true, &[], &held(moved));
    assert_eq!(ran.stdout, "guard=1\n", "{ran:?}");
    assert_eq!(stamps(root.path(), ".zcompdump-test"), 0);
}

#[test]
fn a_directory_replaced_by_a_link_to_one_long_unchanged_takes_the_full_path() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    settle();
    settle();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    let completions = root.path().join("completions");
    fs::rename(&completions, root.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(&other, &completions).unwrap();
    assert_eq!(startup(root.path(), true), comps(":", FULL));
    assert_eq!(startup(root.path(), true), comps(":", LOADED));
    fs::remove_file(&completions).unwrap();
    fs::rename(root.path().join("moved"), &completions).unwrap();
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
}

#[test]
fn a_stamp_written_on_another_host_takes_the_full_path() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true).1, LOADED);
    let elsewhere = "HOST=elsewhere; ";
    assert_eq!(started_after(root.path(), true, &[], elsewhere).1, FULL);
    assert_eq!(started_after(root.path(), true, &[], elsewhere).1, LOADED);
    assert_eq!(startup(root.path(), true).1, FULL);
}

#[test]
fn a_dump_kept_under_zdotdir_is_guarded_like_one_under_home() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    let zdotdir = root.path().join("zdot");
    fs::create_dir(&zdotdir).unwrap();
    let zdot = zdotdir.to_string_lossy().into_owned();
    let env = &[("ZDOTDIR", zdot.as_str())][..];
    assert!(build(root.path()).success());
    assert_eq!(started(root.path(), true, env), comps("_fixturecmd:", FULL));
    assert!(zdotdir.join(".zcompdump.fpath").is_file());
    assert!(!root.path().join(".zcompdump").exists());
    assert_eq!(
        started(root.path(), true, env),
        comps("_fixturecmd:", LOADED)
    );
    assert_same(
        &state(root.path(), true, env),
        &state(root.path(), false, env),
    );
}

#[test]
fn wordcode_of_a_dump_that_was_replaced_is_not_run() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    wordcode(root.path()).unwrap();
    let dump = root.path().join(".zcompdump");
    let written = fs::metadata(&dump).unwrap().modified().unwrap();
    let staged = root.path().join("staged");
    fs::copy(&dump, &staged).unwrap();
    mark(&staged);
    let file = fs::File::options().write(true).open(&staged).unwrap();
    file.set_modified(written).unwrap();
    fs::rename(&staged, &dump).unwrap();
    assert_eq!(
        marked(root.path(), true),
        format!("_marked {}\n", dump.display())
    );
}

const COMPILE: &str = "source zsh/rc.zsh >/dev/null 2>&1; _dot_zsh_dump_compile $HOME/.zcompdump own 2>/dev/null; print -r -- $?";

#[test]
fn a_dump_that_holds_more_than_compdump_writes_gets_no_wordcode() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    let dump = root.path().join(".zcompdump");
    let written = fs::read_to_string(&dump).unwrap();
    fs::hard_link(&dump, root.path().join(".zcompdump.fpath.own")).unwrap();
    let code = root.path().join(".zcompdump.fpath.own.zwc");
    settle();
    assert_eq!(shell(root.path(), true, &[], COMPILE).stdout, "0\n");
    assert!(code.is_file());
    for line in [
        "true",
        "zle -C _a .complete-word _b && true",
        "autoload -Uz _fixturecmd $x",
        "_comps=(\nunquoted '_x'\n)",
    ] {
        fs::remove_file(&code).unwrap();
        fs::write(&dump, format!("{written}{line}\n")).unwrap();
        settle();
        assert_eq!(
            shell(root.path(), true, &[], COMPILE).stdout,
            "1\n",
            "{line}"
        );
        assert!(!code.exists(), "{line}");
        fs::write(&code, "").unwrap();
    }
}

#[test]
fn a_dump_with_wordcode_beside_it_is_loaded_as_the_sources_load_it() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    assert!(build(root.path()).success());
    startup(root.path(), true);
    wordcode(root.path()).unwrap();
    shell(root.path(), true, &[], "zcompile $HOME/.zcompdump");
    assert!(root.path().join(".zcompdump.zwc").is_file());
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    let traced = shell(root.path(), true, &[], "setopt xtrace; source zsh/rc.zsh");
    let call = traced
        .stderr
        .lines()
        .find(|line| line.contains("> compinit -C"))
        .unwrap();
    assert!(call.ends_with("> compinit -C"), "{call}");
}

#[test]
fn a_compinit_call_that_ends_a_chain_is_guarded() {
    let chained = plain(COMPLETIONS, "true").replace("compinit\ntrue", "compinit && compinit -u");
    let root = with_omz(&chained);
    assert!(build(root.path()).success());
    let text = bundle(root.path());
    assert!(text.contains("autoload -Uz compinit && {\nif "), "{text}");
    assert!(guards(&text, " -u", "compinit -C -u \"$"), "{text}");
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    assert_same(
        &state(root.path(), true, &[]),
        &state(root.path(), false, &[]),
    );
}

#[test]
fn a_compinit_call_that_shares_its_line_is_guarded_where_it_stands() {
    for (line, args, after) in [
        ("compinit; compinit", "", "fi\n"),
        (
            "compinit; compinit -u; shared=$?  # kept",
            " -u",
            "fi; shared=$?  # kept\n",
        ),
    ] {
        let shared = plain(COMPLETIONS, "true").replace("compinit\ntrue", line);
        let root = with_omz(&shared);
        assert!(build(root.path()).success());
        let text = bundle(root.path());
        assert!(text.contains("autoload -Uz compinit; if "), "{text}");
        let then = format!(
            "compinit -C{args} \"${{_dot_zsh_dump_code[@]}}\"\n_dot_zsh_audited\nelse\n{}{after}",
            full_path(args, "")
        );
        assert!(guards(&text, args, &then), "{text}");
        assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
        assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
        assert_same(
            &state(root.path(), true, &[]),
            &state(root.path(), false, &[]),
        );
        let status = "source zsh/rc.zsh; print -r -- ${shared-unset}";
        assert_eq!(
            shell(root.path(), true, &[], status).stdout,
            shell(root.path(), false, &[], status).stdout
        );
    }
}

// zsh's own word on whether the bundle is one it can read
fn parses(root: &Path) -> bool {
    let bundle = root.join(".cache/build/zshrc.zsh");
    Bin::new("zsh").arg("-nf").arg(bundle).run().success()
}

// the config with `rest` written straight behind `autoload -Uz compinit`, which no build decides
fn behind_autoload(rest: &str) -> String {
    plain(COMPLETIONS, "true").replace("compinit\ntrue", &format!("compinit{rest}"))
}

#[test]
fn a_call_with_other_text_in_or_before_it_on_its_lines_stays_as_written() {
    for rest in [
        " <<EOF >/dev/null && compinit -u\ntext\nEOF",
        " <<EOF >/dev/null; compinit -u\ntext\nEOF",
        " <<<text >/dev/null && compinit -u",
        " <<<text >/dev/null; compinit -u",
        " && compinit \\\n  -u",
        "; compinit \\\n  -u",
        " && compinit  -u",
        "; compinit  -u",
    ] {
        let root = with_omz(&behind_autoload(rest));
        assert!(build(root.path()).success(), "{rest}");
        let text = bundle(root.path());
        let written = format!("\nautoload -Uz compinit{rest}\n");
        assert!(text.contains(&written), "{rest}: {text}");
        assert!(!text.contains("_dot_zsh_dump"), "{rest}: {text}");
        assert!(parses(root.path()), "{rest}: {text}");
        assert_eq!(startup(root.path(), true).1, FULL, "{rest}");
        assert_same(
            &state(root.path(), true, &[]),
            &state(root.path(), false, &[]),
        );
    }
}

#[test]
fn a_comment_or_a_continuation_around_a_guarded_call_keeps_the_bundle_readable() {
    for (rest, kept) in [
        (" && compinit -u # once", "compinit && {\nif "),
        (" && \\\ncompinit -u", "compinit && \\\n{\nif "),
        (" && # why\ncompinit -u", "compinit && # why\n{\nif "),
        ("; compinit -u # once", "\nfi # once\n"),
        (
            "; compinit -u; cat <<EOF >/dev/null\ntext\nEOF",
            "\nfi; cat <<EOF >/dev/null\ntext\nEOF\n",
        ),
    ] {
        let root = with_omz(&behind_autoload(rest));
        assert!(build(root.path()).success(), "{rest}");
        let text = bundle(root.path());
        assert!(text.contains(kept), "{rest}: {text}");
        assert!(guards(&text, " -u", "compinit -C -u \"$"), "{rest}: {text}");
        assert!(parses(root.path()), "{rest}: {text}");
        assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
        assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
        assert_same(
            &state(root.path(), true, &[]),
            &state(root.path(), false, &[]),
        );
    }
}

#[test]
fn a_chain_in_a_group_with_a_redirection_stays_as_written() {
    for group in [
        "{ autoload -Uz compinit && compinit -u } 2>/dev/null",
        "{\n  autoload -Uz compinit && compinit -u\n} 2>/dev/null",
        "{\n  autoload -Uz compinit; compinit -u\n} 2>/dev/null",
    ] {
        let root = with_omz(&plain(COMPLETIONS, group));
        assert!(build(root.path()).success(), "{group}");
        let text = bundle(root.path());
        assert!(text.contains(&format!("\n{group}\n")), "{group}: {text}");
        assert!(!text.contains("_dot_zsh_dump"), "{group}: {text}");
        assert!(parses(root.path()), "{group}: {text}");
        assert_eq!(startup(root.path(), true).1, FULL, "{group}");
        assert_same(
            &state(root.path(), true, &[]),
            &state(root.path(), false, &[]),
        );
    }
}

#[test]
fn a_compinit_call_with_other_options_stays_as_written() {
    for call in [
        "compinit -D",
        "compinit -C",
        "compinit -w",
        "compinit -d -i",
        "compinit -u 2>/dev/null",
        "LC_ALL=C compinit",
        "compinit -u && print loaded",
    ] {
        let root = with_omz(&plain(COMPLETIONS, call));
        assert!(build(root.path()).success());
        let text = bundle(root.path());
        assert!(!text.contains("_dot_zsh_dump"), "{call}: {text}");
        assert!(text.contains(&format!("\n{call}\n")), "{call}: {text}");
    }
}

#[test]
fn an_oh_my_zsh_section_not_known_here_is_reported_and_keeps_its_metadata_reads() {
    let drifted = SECTION.replace("zcompdump_refresh=0\n", "zcompdump_refresh=0\n: drifted\n");
    let root = with_omz(&format!("{PREAMBLE}{drifted}"));
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built
            .stderr
            .contains("oh-my-zsh completion section: unrecognized definition 0x"),
        "{built:?}"
    );
    let text = bundle(root.path());
    assert!(
        text.contains("if ! _omz_compdump_has_metadata; then"),
        "{text}"
    );
    assert!(text.contains("compinit -C -u -d"), "{text}");

    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    assert_same(
        &state(root.path(), true, &[]),
        &state(root.path(), false, &[]),
    );
}

#[test]
fn a_here_document_before_a_guarded_compinit_keeps_its_text() {
    let call = "cat <<EOF >/dev/null && compinit -u\ntext\nEOF";
    let root = with_omz(&plain(COMPLETIONS, call));
    assert!(build(root.path()).success());
    let text = bundle(root.path());
    assert!(text.contains("\ntext\nEOF\n"), "{text}");
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", FULL));
}

#[test]
fn a_directory_replaced_by_a_link_takes_the_full_path() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    fs::create_dir(root.path().join("other")).unwrap();
    settle();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    assert_eq!(startup(root.path(), true), comps("_fixturecmd:", LOADED));
    let completions = root.path().join("completions");
    fs::rename(&completions, root.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(root.path().join("other"), &completions).unwrap();
    assert_eq!(startup(root.path(), true), comps(":", FULL));
}

#[test]
fn verify_writes_no_stamp_beside_a_dump_compinit_keeps_at_its_default() {
    let root = with_omz(&plain(COMPLETIONS, "compinit"));
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc)
        .unwrap()
        .replace("[[ -z $NO_BUNDLE &&", "[[ -z $NO_BUNDLE$DOT_ZSH_SKIP &&");
    fs::write(&rc, text).unwrap();
    fs::write(root.path().join(".zshrc"), "source $HOME/zsh/rc.zsh\n").unwrap();
    assert!(dot_zsh(root.path(), &[]).success());
    startup(root.path(), true);
    let stamp = root.path().join(".zcompdump.fpath");
    assert!(stamp.is_file());
    fs::remove_file(&stamp).unwrap();
    let dump = fs::read(root.path().join(".zcompdump")).unwrap();
    let verified = dot_zsh(root.path(), &["verify", "--json"]);
    assert_eq!(verified.stdout, MATCHES, "{verified:?}");
    assert_eq!(fs::read(root.path().join(".zcompdump")).unwrap(), dump);
    assert!(!stamp.exists());
}
