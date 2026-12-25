#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

use std::fs;
use std::path::Path;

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
  # Load only from secure directories
  # Reset the flag compinit sets when -i excludes insecure entries
  unset _comp_secure
  compinit -i -d "$ZSH_COMPDUMP"
  # If completion insecurities exist, warn the user
  [[ "$_comp_secure" == yes ]] && handle_completion_insecurities &|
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

const PREAMBLE: &str = r##"fpath=("$HOME/completions" $fpath)
autoload -U compaudit compinit zrecompile
compaudit() { print -r -- audit >> "$HOME/audit.log"; return 0 }
ZSH_DISABLE_COMPFIX=true
ZSH_COMPDUMP="$HOME/.zcompdump-test"
zcompdump_revision="#omz revision: test"
zcompdump_fpath="#omz fpath: $fpath"
"##;

fn fixture() -> tempfile::TempDir {
    let omz = format!("{PREAMBLE}{SECTION}");
    tree_pairs(&[
        (
            "config.toml",
            "output = \".cache/build\"\nambient = [\"HOME\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\n",
        ),
        (
            "zsh/rc.zsh",
            "# dot-zsh: omit\nif [[ -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.zsh ]]; then\n  source $HOME/.cache/build/zshrc.zsh\n  return\nfi\nsource \"$HOME/zsh/omz.zsh\"\n",
        ),
        ("zsh/omz.zsh", &omz),
        (
            "completions/_fixturecmd",
            "#compdef fixturecmd\n_message fixture\n",
        ),
    ])
}

fn build(root: &Path) -> Ran {
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .home(root)
        .run()
}

fn startup(root: &Path, bundle: bool) -> (String, usize) {
    let mut command = Bin::new("zsh")
        .args([
            "-fc",
            "source zsh/rc.zsh; print -r -- ${_comps[fixturecmd]}:${_comps[newcmd]}",
        ])
        .current_dir(root)
        .home(root);
    if !bundle {
        command = command.env("NO_BUNDLE", "1");
    }
    let ran = command.run();
    assert!(ran.success(), "{ran:?}");
    let audits = fs::read_to_string(root.join("audit.log"))
        .unwrap_or_default()
        .lines()
        .count();
    (ran.stdout.trim().to_string(), audits)
}

fn verifiable(omz_edit: impl Fn(String) -> String) -> tempfile::TempDir {
    let root = fixture();
    let omz = root.path().join("zsh/omz.zsh");
    let text = fs::read_to_string(&omz)
        .unwrap()
        .replace(
            "compaudit() { print -r -- audit >> \"$HOME/audit.log\"; return 0 }\n",
            "",
        )
        .replace(
            "ZSH_COMPDUMP=\"$HOME/.zcompdump-test\"",
            "[[ -z $ZSH_COMPDUMP ]] && ZSH_COMPDUMP=\"$HOME/.zcompdump-test\"",
        );
    fs::write(&omz, omz_edit(text)).unwrap();
    let rc = root.path().join("zsh/rc.zsh");
    let text = fs::read_to_string(&rc)
        .unwrap()
        .replace("[[ -z $NO_BUNDLE &&", "[[ -z $NO_BUNDLE$DOT_ZSH_SKIP &&");
    fs::write(&rc, text).unwrap();
    fs::write(root.path().join(".zshrc"), "source $HOME/zsh/rc.zsh\n").unwrap();
    root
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
fn what_only_a_full_compinit_leaves_on_a_settled_dump_is_reported() {
    let root = verifiable(|text| {
        text.replace(
            "autoload -U compaudit compinit zrecompile\n",
            "autoload -U compaudit compinit zrecompile\nautoload +X compaudit\nfunctions -c compaudit _audit\ncompaudit() { typeset -g audited=1; _audit \"$@\" }\n",
        )
    });
    assert!(dot_zsh(root.path(), &[]).success());
    let audited = |verified: Ran| {
        let report: serde_json::Value = serde_json::from_str(&verified.stdout)
            .unwrap_or_else(|error| panic!("{error}: {verified:?}"));
        assert_eq!(
            report["differences"].as_array().unwrap().len(),
            1,
            "{report}"
        );
        let difference = &report["differences"][0];
        assert_eq!(difference["name"], "audited", "{report}");
        assert_eq!(difference["bundle"], serde_json::Value::Null, "{report}");
        assert_eq!(difference["sources"], "1", "{report}");
    };
    audited(dot_zsh(root.path(), &["verify", "--json"]));
    startup(root.path(), true);
    audited(dot_zsh(root.path(), &["verify", "--json"]));
}

#[test]
fn a_current_dump_is_loaded_without_an_audit() {
    let root = fixture();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    let bundle = fs::read_to_string(root.path().join(".cache/build/zshrc.zsh")).unwrap();
    assert!(bundle.contains("compinit -C -d"), "{bundle}");

    assert_eq!(startup(root.path(), true), ("_fixturecmd:".to_string(), 1));
    assert!(root.path().join(".zcompdump-test.fpath").is_file());
    assert_eq!(startup(root.path(), true), ("_fixturecmd:".to_string(), 1));
    assert_eq!(startup(root.path(), false).0, "_fixturecmd:");
}

#[test]
fn a_new_completion_function_appears_after_the_next_build() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), true);
    fs::write(
        root.path().join("completions/_newcmd"),
        "#compdef newcmd\n_message new\n",
    )
    .unwrap();
    assert_eq!(startup(root.path(), true).0, "_fixturecmd:");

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

#[test]
fn a_dump_rebuilt_without_the_bundle_takes_the_full_path() {
    let root = fixture();
    assert!(build(root.path()).success());
    let (_, audits) = startup(root.path(), true);
    let dump = root.path().join(".zcompdump-test");
    let later = fs::metadata(root.path().join(".zcompdump-test.fpath"))
        .unwrap()
        .modified()
        .unwrap()
        + std::time::Duration::from_secs(1);
    fs::File::options()
        .write(true)
        .open(&dump)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert_eq!(
        startup(root.path(), true),
        ("_fixturecmd:".to_string(), audits + 1)
    );
    assert_eq!(
        startup(root.path(), true),
        ("_fixturecmd:".to_string(), audits + 1)
    );
}

#[test]
fn a_changed_fpath_takes_the_full_path() {
    let root = fixture();
    assert!(build(root.path()).success());
    let (_, audits) = startup(root.path(), true);
    fs::write(root.path().join(".zcompdump-test.fpath"), "/elsewhere\n").unwrap();
    assert_eq!(
        startup(root.path(), true),
        ("_fixturecmd:".to_string(), audits + 1)
    );
}
