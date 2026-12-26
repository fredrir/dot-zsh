#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
#![cfg(unix)]

use std::fs;
use std::path::Path;

mod support;

use support::{Bin, Ran, executable, tree_pairs};

const ENVTOOL: &str =
    "#!/bin/sh\necho envtool >> \"$PROBE_LOG\"\nprintf 'export TOOL_HOME=/tool\\ntool_seen=1\\n'\n";

const DRIVER: &str = r#"setopt no_function_argzero
source zsh/env.zsh
if [[ -o login ]]; then
  [[ -o global_rcs && -r sys/zprofile ]] && source sys/zprofile
  [[ -r $HOME/.zprofile ]] && source $HOME/.zprofile
fi
if [[ -o interactive ]]; then
  [[ -o global_rcs && -r sys/zshrc ]] && source sys/zshrc
  setopt function_argzero
  source zsh/rc.zsh
fi
print -r -- "order=$order late=${late-unset} tool=${TOOL_HOME-unset} flag=${_dot_zsh_rcs-unset} global=$options[globalrcs] path=$PATH man=${MANPATH-unset}""#;

// an emulation set for the statements after it, which the bundle would hold parsed under zsh's own
const OUTLASTING: &str = "emulate sh\norder+=(zprofile)\nemulate zsh\n";

fn zprofile() -> String {
    let path_helper = if cfg!(target_os = "macos") {
        "eval `path_helper -s`\n"
    } else {
        ""
    };
    format!("order+=(zprofile:$0)\n[[ -n $STOP ]] && return\nlate=1\n{path_helper}")
}

fn fixture() -> tempfile::TempDir {
    let root = tree_pairs(&[
        (
            "zsh/env.zsh",
            "export CONF=\"$HOME/zsh\"\n# dot-zsh: omit\n[[ -o interactive && -o global_rcs && -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.rcs.zsh ]] && source $HOME/.cache/build/zshrc.rcs.zsh\n",
        ),
        (
            "zsh/rc.zsh",
            "# dot-zsh: omit\nif [[ -z $NO_BUNDLE && -r $HOME/.cache/build/zshrc.zsh ]]; then\n  source $HOME/.cache/build/zshrc.zsh\n  return\nfi\norder+=(rc)\n",
        ),
        (
            "zsh/profile.zsh",
            "# dot-zsh: omit\n(( ${+_dot_zsh_rcs} )) && return\norder+=(profile)\n[[ -x $HOME/bin/envtool ]] && eval \"$($HOME/bin/envtool shellenv)\"\n",
        ),
        ("sys/zshrc", "order+=(zshrc)\nsetopt combining_chars\n"),
        ("ph/etc/paths", "/usr/bin\n/bin\n/ph/bin\n"),
        ("ph/etc/paths.d/10-x", "/x/bin\n/usr/bin\n"),
        ("ph/etc/manpaths", "/usr/share/man\n"),
    ]);
    let path = root.path();
    fs::write(path.join("sys/zprofile"), zprofile()).unwrap();
    let config = format!(
        "output = \".cache/build\"\nambient = [\"HOME\"]\n\n[[target]]\nname = \"zshrc\"\nsource = \"zsh/rc.zsh\"\nenv = [\"zsh/env.zsh\"]\nprofile = \"zsh/profile.zsh\"\nsystem = true\n\n[system]\ndir = \"{sys}\"\nambient = [\"HOME\"]\npath_helper_root = \"{ph}\"\n\n[fold]\ncommands = [\"envtool shellenv\"]\n",
        sys = path.join("sys").display(),
        ph = path.join("ph").display(),
    );
    fs::write(path.join("config.toml"), config).unwrap();
    fs::create_dir_all(path.join("bin")).unwrap();
    executable(&path.join("bin/envtool"), ENVTOOL);
    executable(
        &path.join("bin/path_helper"),
        &format!(
            "#!/bin/sh\nPATH_HELPER_ROOT={} exec /usr/libexec/path_helper \"$@\"\n",
            path.join("ph").display()
        ),
    );
    std::os::unix::fs::symlink(path.join("zsh/profile.zsh"), path.join(".zprofile")).unwrap();
    root
}

fn search_path(root: &Path) -> String {
    format!("{}:/usr/bin:/bin", root.join("bin").display())
}

fn build(root: &Path) -> Ran {
    Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .home(root)
        .env("PATH", search_path(root))
        .env("PROBE_LOG", root.join("build.log"))
        .run()
}

fn startup(root: &Path, flags: &str, bundle: bool, extra: &[(&str, &str)]) -> Ran {
    let mut command = Bin::new("zsh")
        .args([flags, DRIVER])
        .current_dir(root)
        .home(root)
        .env("PATH", search_path(root))
        .env("PROBE_LOG", root.join("run.log"))
        .env_remove("MANPATH");
    if !bundle {
        command = command.env("NO_BUNDLE", "1");
    }
    for (name, value) in extra {
        command = command.env(name, value);
    }
    command.run()
}

fn same(root: &Path, flags: &str, extra: &[(&str, &str)]) -> String {
    let sources = startup(root, flags, false, extra);
    let bundle = startup(root, flags, true, extra);
    assert!(
        sources.success() && bundle.success(),
        "{sources:?} {bundle:?}"
    );
    assert_eq!(bundle.stdout, sources.stdout, "{flags}");
    bundle.stdout
}

fn guard(root: &Path) -> std::path::PathBuf {
    root.join(".cache/build/zshrc.rcs.zsh")
}

fn settle_wordcode(root: &Path) {
    let wordcode = root.join(".cache/build/zshrc.zsh.zwc");
    for _ in 0..50 {
        if wordcode.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_millis(1100));
}

fn bundle_text(root: &Path) -> String {
    fs::read_to_string(root.join(".cache/build/zshrc.zsh")).unwrap()
}

#[test]
fn login_and_interactive_shells_run_the_global_files_in_order() {
    let root = fixture();
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(guard(root.path()).exists());

    let login = same(root.path(), "-filc", &[]);
    assert!(
        login
            .contains("order=zprofile:zsh profile zshrc rc late=1 tool=/tool flag=unset global=on"),
        "{login}"
    );
    let interactive = same(root.path(), "-fic", &[]);
    assert!(
        interactive.contains("order=zshrc rc late=unset tool=unset flag=unset global=on"),
        "{interactive}"
    );
    let script = same(root.path(), "-flc", &[]);
    assert!(
        script.contains("order=zprofile:zsh profile late=1 tool=/tool"),
        "{script}"
    );
    same(root.path(), "-fc", &[]);
}

#[test]
fn a_return_in_a_global_file_leaves_only_that_file() {
    let root = fixture();
    assert!(build(root.path()).success());
    let login = same(root.path(), "-filc", &[("STOP", "1")]);
    assert!(
        login.contains("order=zprofile:zsh profile zshrc rc late=unset"),
        "{login}"
    );
}

#[test]
fn folded_profile_commands_do_not_run_at_startup() {
    let root = fixture();
    assert!(build(root.path()).success());
    startup(root.path(), "-filc", true, &[]);
    assert_eq!(
        fs::read_to_string(root.path().join("run.log")).unwrap_or_default(),
        ""
    );
    startup(root.path(), "-flc", true, &[]);
    assert_eq!(
        fs::read_to_string(root.path().join("run.log")).unwrap(),
        "envtool\n"
    );
}

#[test]
fn an_uncompilable_global_file_keeps_every_global_file_with_zsh() {
    let root = fixture();
    assert!(build(root.path()).success());
    assert!(guard(root.path()).exists());
    fs::write(root.path().join("sys/zprofile"), OUTLASTING).unwrap();
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built.stderr.contains(
            "emulate sets another emulation for what zsh reads next; global startup files left to zsh"
        ),
        "{}",
        built.stderr
    );
    assert!(!guard(root.path()).exists());
    assert!(!bundle_text(root.path()).contains("_dot_zsh_rcs"));
    let login = same(root.path(), "-filc", &[]);
    assert!(login.contains("order=zprofile profile zshrc rc"), "{login}");
}

#[test]
fn a_profile_that_is_not_the_linked_one_keeps_the_global_files_with_zsh() {
    let root = fixture();
    fs::remove_file(root.path().join(".zprofile")).unwrap();
    fs::write(root.path().join(".zprofile"), "order+=(other)\n").unwrap();
    let built = build(root.path());
    assert!(
        built.stderr.contains("is not linked to"),
        "{}",
        built.stderr
    );
    assert!(!guard(root.path()).exists());
    let login = same(root.path(), "-filc", &[]);
    assert!(
        login.contains("order=zprofile:zsh other zshrc rc"),
        "{login}"
    );
}

#[test]
fn a_global_file_changed_since_the_build_is_read_by_zsh_again() {
    let root = fixture();
    assert!(build(root.path()).success());
    let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    fs::File::options()
        .write(true)
        .open(guard(root.path()))
        .unwrap()
        .set_modified(earlier)
        .unwrap();
    fs::write(root.path().join("sys/zshrc"), "order+=(zshrc2)\n").unwrap();
    let login = same(root.path(), "-filc", &[]);
    assert!(login.contains("zshrc2 rc"), "{login}");
    settle_wordcode(root.path());
    assert!(build(root.path()).stdout.contains("updated"));
    let rebuilt = startup(root.path(), "-filc", true, &[]);
    assert!(rebuilt.stdout.contains("zshrc2 rc"), "{rebuilt:?}");
    assert!(bundle_text(root.path()).contains("order+=(zshrc2)"));
}

fn append(path: &Path, text: &str) {
    let current = fs::read_to_string(path).unwrap();
    fs::write(path, current + text).unwrap();
}

fn same_as_text(root: &Path, flags: &str) -> String {
    let _ = fs::remove_file(root.join(".cache/build/zshrc.zsh.zwc"));
    same(root, flags, &[])
}

#[test]
fn aliases_a_global_file_sets_expand_as_zsh_reads_the_sources() {
    let root = fixture();
    append(
        &root.path().join("sys/zshrc"),
        "alias greet='print -r -- greeted'\n",
    );
    append(&root.path().join("zsh/rc.zsh"), "greet\n");
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(guard(root.path()).exists());
    for flags in ["-fic", "-filc"] {
        assert!(same(root.path(), flags, &[]).contains("greeted\n"));
        assert!(same_as_text(root.path(), flags).contains("greeted\n"));
    }

    fs::write(root.path().join("sys/zprofile"), OUTLASTING).unwrap();
    let kept = build(root.path());
    assert!(
        kept.stderr.contains("global startup files left to zsh"),
        "{kept:?}"
    );
    assert!(!guard(root.path()).exists());
    for flags in ["-fic", "-filc"] {
        assert!(same(root.path(), flags, &[]).contains("greeted\n"));
        assert!(same_as_text(root.path(), flags).contains("greeted\n"));
    }
}

#[test]
fn an_alias_only_login_files_set_expands_in_login_shells_only() {
    let root = fixture();
    let zprofile = root.path().join("sys/zprofile");
    let text = fs::read_to_string(&zprofile).unwrap();
    fs::write(&zprofile, format!("alias hello='print -r -- hi'\n{text}")).unwrap();
    append(&root.path().join("sys/zshrc"), "hello\n");
    append(&root.path().join("zsh/rc.zsh"), "hello\n");
    let built = build(root.path());
    let unknown_after = built
        .stderr
        .lines()
        .all(|line| line.contains(": alias hello: ") && line.ends_with("; nothing known after it"));
    assert!(built.success() && unknown_after, "{built:?}");
    assert!(same(root.path(), "-filc", &[]).contains("hi\nhi\n"));
    assert!(same_as_text(root.path(), "-filc").contains("hi\nhi\n"));
    assert!(!same(root.path(), "-fic", &[]).contains("hi\n"));
    assert!(!same_as_text(root.path(), "-fic").contains("hi\n"));
}

#[cfg(target_os = "macos")]
#[test]
fn the_path_helper_emulation_matches_path_helper() {
    let data = tree_pairs(&[
        ("etc/paths", "/usr/bin\n/bin\n/usr/bin\n\n/p/bin"),
        ("etc/paths.d/10-b", "/b\n"),
        ("etc/paths.d/9-a", "/a\n/usr/bin\n"),
        ("etc/paths.d/.hidden", "/hidden\n"),
        ("etc/manpaths", "/usr/share/man\n"),
        ("etc/manpaths.d/x", "/m\n"),
    ]);
    let wrapper = data.path().join("path_helper");
    executable(
        &wrapper,
        &format!(
            "#!/bin/sh\necho run >> {log}\nPATH_HELPER_ROOT={root} exec /usr/libexec/path_helper \"$@\"\n",
            log = data.path().join("runs").display(),
            root = data.path().display()
        ),
    );
    let runs = || {
        fs::read_to_string(data.path().join("runs"))
            .unwrap_or_default()
            .len()
    };
    let roots = [
        (
            data.path().to_str().unwrap().to_string(),
            wrapper.display().to_string(),
        ),
        (String::new(), "/usr/libexec/path_helper".to_string()),
    ];
    let cases: &[(Option<&str>, Option<&str>)] = &[
        (Some(""), None),
        (Some("/usr/bin:/x:/x::/b:"), None),
        (Some("/x"), Some("")),
        (Some("/x"), Some("/m2:/usr/share/man::/m2")),
        (Some("/a b:/c:/a b"), None),
        (Some("/a  b"), None),
        (Some("/a$HOME:/q\"x"), Some("/m`x`")),
        (Some("/a\tb"), None),
        (None, None),
    ];
    let report = r#"print -r -- "$PATH|${(t)PATH}|${MANPATH-unset}|${(t)MANPATH}""#;
    for (root, command) in &roots {
        let helper = dot_zsh::integrations::path_helper::PathHelper::load(root).unwrap();
        let original = format!("eval `{command} -s`");
        let emulated = helper.code(&original);
        for (index, (path, manpath)) in cases.iter().enumerate() {
            let run = |script: String| {
                let mut zsh = Bin::new("/bin/zsh")
                    .args(["-fc", &format!("{script}\n{report}")])
                    .env_remove("PATH_HELPER_ROOT")
                    .env_remove("MANPATH")
                    .env_remove("PATH");
                if let Some(path) = path {
                    zsh = zsh.env("PATH", path);
                }
                if let Some(manpath) = manpath {
                    zsh = zsh.env("MANPATH", manpath);
                }
                zsh.run()
            };
            let real = run(original.clone());
            let before = runs();
            let native = run(emulated.clone());
            if index < 5 {
                assert_eq!(runs(), before, "{path:?} fell back to path_helper");
            }
            assert!(real.success() && native.success(), "{real:?} {native:?}");
            assert_eq!(native.stdout, real.stdout, "{root:?} {path:?} {manpath:?}");
        }
    }
}

#[test]
fn without_path_a_command_is_not_searched_for_in_the_working_directory() {
    let root = fixture();
    fs::write(
        root.path().join("sys/zshrc"),
        "order+=(zshrc)\n[[ \"$(locale LC_CTYPE)\" == \"UTF-8\" ]] && order+=(utf8)\n",
    )
    .unwrap();
    executable(&root.path().join("locale"), "#!/bin/sh\necho UTF-8\n");
    let built = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.path().join("config.toml"))
        .home(root.path())
        .current_dir(root.path())
        .run();
    assert!(built.success(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(bundle.contains("$(locale LC_CTYPE)"), "{bundle}");
    assert!(!bundle.contains("langinfo"), "{bundle}");
}

#[cfg(target_os = "macos")]
#[test]
fn path_helper_data_that_cannot_be_read_is_a_warning() {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture();
    let dir = root.path().join("ph/etc/paths.d");
    let mode = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    let built = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .args(["--dry-run", "--json", "--config"])
        .arg(root.path().join("config.toml"))
        .home(root.path())
        .env("PATH", search_path(root.path()))
        .env("PROBE_LOG", root.path().join("build.log"))
        .run();
    mode(0o700);
    assert!(built.success(), "{built:?}");
    let targets: serde_json::Value = serde_json::from_str(&built.stdout).unwrap();
    let note = format!(
        "path_helper: {}: read: Permission denied (os error 13); left to runtime",
        dir.display()
    );
    assert_eq!(
        targets[0]["warnings"],
        serde_json::json!([note]),
        "{built:?}"
    );
    assert_eq!(targets[0]["skipped"], serde_json::json!([]), "{built:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn the_ctype_codeset_comes_from_langinfo_like_locale_prints_it() {
    let root = fixture();
    fs::write(
        root.path().join("sys/zshrc"),
        "order+=(zshrc)\nif [[ ! -x /usr/bin/locale ]] || [[ \"$(locale LC_CTYPE)\" == \"UTF-8\" ]]; then\n  order+=(utf8)\nfi\n",
    )
    .unwrap();
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(
        bundle.contains("[[ \"${${langinfo[CODESET]}:-$(locale LC_CTYPE)}\" == \"UTF-8\" ]]"),
        "{bundle}"
    );
    assert!(bundle.contains("zmodload zsh/langinfo"), "{bundle}");
    for (lang, utf8) in [
        ("en_US.UTF-8", true),
        ("C", false),
        ("nb_NO.ISO8859-1", false),
    ] {
        let env = [("LANG", lang), ("LC_ALL", ""), ("LC_CTYPE", "")];
        let order = same(root.path(), "-fic", &env);
        assert_eq!(order.contains("zshrc utf8 rc"), utf8, "{lang}: {order}");
    }
}

// A global zprofile as Arch has it, over a profile of its own: `@` stands for the fixture's root.
fn emulated(profile: &str, scripts: &[(&str, &str)]) -> tempfile::TempDir {
    let root = fixture();
    let path = root.path();
    let placed = |text: &str| text.replace('@', &path.display().to_string());
    fs::create_dir_all(path.join("etc/profile.d")).unwrap();
    fs::write(path.join("etc/profile"), placed(profile)).unwrap();
    for (name, text) in scripts {
        fs::write(path.join("etc/profile.d").join(name), placed(text)).unwrap();
    }
    let zprofile = "order+=(zprofile)\nemulate sh -c 'source @/etc/profile'\norder+=(read)\n";
    fs::write(path.join("sys/zprofile"), placed(zprofile)).unwrap();
    root
}

const PROFILE: &str = r#"append_path () {
    case ":$PATH:" in
        *:"$1":*)
            ;;
        *)
            PATH="${PATH:+$PATH:}$1"
    esac
}
append_path '/profile/bin'
export PATH
if test -d @/etc/profile.d/; then
	for script in @/etc/profile.d/*.sh; do
		test -r "$script" && . "$script"
	done
	unset script
fi
unset -f append_path
if test "$BASH" && test -r @/etc/bashrc; then
	. @/etc/bashrc
fi
"#;

fn compiled(built: &Ran, root: &Path) {
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    assert!(built.stdout.contains("system compiled"), "{built:?}");
    assert!(guard(root).exists());
}

fn every_shell(root: &Path, extra: &[(&str, &str)]) -> String {
    for flags in ["-fic", "-flc", "-fc"] {
        same(root, flags, extra);
    }
    same(root, "-filc", extra)
}

#[test]
fn code_emulate_runs_stays_as_written_and_its_files_are_read_for_what_they_set() {
    let split = "words='a b'\nfor word in $words; do split=\"$split$word,\"; done\norder+=(\"$split\" \"zero:$0\")\n";
    let bash = "[ -n \"${BASH_VERSION:-}\" ] || return 0\norder+=(bash)\nshopt -q promptvars || return 0\n";
    let scripts = [
        ("10-split.sh", split),
        ("20-bash.sh", bash),
        (
            "30-path.sh",
            "export() { order+=(function); }\nappend_path '/script/bin'\nexport late=emulated\n",
        ),
    ];
    let root = emulated(PROFILE, &scripts);
    fs::write(root.path().join("etc/bashrc"), "order+=(bashrc)\n").unwrap();
    append(&root.path().join("zsh/rc.zsh"), "print -r -- compiled\n");
    let built = build(root.path());
    compiled(&built, root.path());
    let bundle = bundle_text(root.path());
    let kept = format!(
        "emulate sh -c 'source {}/etc/profile'\n",
        root.path().display()
    );
    assert!(bundle.contains(&kept), "{bundle}");
    assert!(bundle.contains("\nprint -r -- compiled\n"), "{bundle}");
    assert!(!bundle.contains("append_path"), "{bundle}");
    let login = every_shell(root.path(), &[]);
    assert!(
        login.contains(
            "order=zprofile a,b, zero:zsh read profile zshrc rc late=emulated tool=/tool"
        ),
        "{login}"
    );
    assert!(login.contains(":/profile/bin:/script/bin "), "{login}");
    let bash = every_shell(root.path(), &[("BASH", "1"), ("BASH_VERSION", "5")]);
    assert!(
        bash.contains("order=zprofile a,b, zero:zsh bash bashrc read"),
        "{bash}"
    );
}

#[test]
fn an_alias_emulated_code_sets_is_expanded_as_zsh_reads_the_sources() {
    let root = fixture();
    append(
        &root.path().join("sys/zshrc"),
        "emulate sh -c 'alias greet=\"print -r -- greeted\"'\nemulate sh -c '[ -n \"$MAYBE\" ] && alias maybe=\"print -r -- maybe-ran\"'\n",
    );
    append(&root.path().join("zsh/rc.zsh"), "greet\nmaybe\n");
    let built = build(root.path());
    assert!(built.success() && guard(root.path()).exists(), "{built:?}");
    for flags in ["-fic", "-filc"] {
        for maybe in ["", "1"] {
            let extra = [("MAYBE", maybe)];
            let ran = same(root.path(), flags, &extra);
            assert!(ran.contains("greeted\n"), "{ran}");
            assert_eq!(ran.contains("maybe-ran\n"), !maybe.is_empty(), "{ran}");
            let _ = fs::remove_file(root.path().join(".cache/build/zshrc.zsh.zwc"));
            assert_eq!(same(root.path(), flags, &extra), ran);
        }
    }

    let login = emulated("alias hello='print -r -- hi'\n", &[]);
    append(&login.path().join("zsh/rc.zsh"), "hello\n");
    assert!(build(login.path()).success());
    assert!(same(login.path(), "-filc", &[]).contains("hi\n"));
    assert!(!same(login.path(), "-fic", &[]).contains("hi\n"));
}

#[test]
fn the_options_emulate_sets_for_its_code_end_with_the_code() {
    for code in [
        "emulate zsh -c 'setopt sh_word_split no_aliases; for word in $words; do order+=(in:$word); done'",
        "emulate sh -c 'for word in $words; do order+=(in:$word); done'",
        "emulate -R sh -o glob_dots -c 'for word in $words; do order+=(in:$word); done'",
        "emulate sh -c 'for word in $words; do order+=(in:$word); done; : /nonexistent/file; . /nonexistent/file; order+=(not)'",
        "emulate sh -c 'emulate ksh; for word in $words; do order+=(in:$word); done'",
        "split() { setopt sh_word_split }\nemulate zsh -c 'split; for word in $words; do order+=(in:$word); done'",
    ] {
        let root = fixture();
        let after =
            "for word in $words; do order+=(out:$word); done\nalias say='print -r -- said'\n";
        fs::write(
            root.path().join("sys/zshrc"),
            format!("order+=(zshrc)\nwords='a b'\n{code}\n{after}"),
        )
        .unwrap();
        append(&root.path().join("zsh/rc.zsh"), "say\n");
        let built = build(root.path());
        assert!(
            built.success() && guard(root.path()).exists(),
            "{code}: {built:?}"
        );
        let ran = same(root.path(), "-fic", &[]);
        assert!(
            ran.contains("said\norder=zshrc in:a in:b out:a b rc late"),
            "{code}: {ran}"
        );
        same(root.path(), "-filc", &[]);
    }
}

#[test]
fn a_return_in_the_code_emulate_runs_leaves_the_global_files_to_zsh() {
    let root = fixture();
    fs::write(
        root.path().join("sys/zprofile"),
        "order+=(zprofile)\nemulate sh -c 'order+=(in); [ -n \"$STOP\" ] && return 3; order+=(on)'\norder+=(after)\n",
    )
    .unwrap();
    let built = build(root.path());
    assert!(
        built
            .stderr
            .contains("top-level return not rewritable; global startup files left to zsh"),
        "{built:?}"
    );
    assert!(!guard(root.path()).exists());
    let stopped = same(root.path(), "-filc", &[("STOP", "1")]);
    assert!(
        stopped.contains("order=zprofile in profile zshrc rc"),
        "{stopped}"
    );
    let ran = same(root.path(), "-filc", &[]);
    assert!(ran.contains("order=zprofile in on after profile"), "{ran}");

    let sourced = emulated(
        "order+=(file)\n[ -n \"$STOP\" ] && return 3\norder+=(on)\n",
        &[],
    );
    compiled(&build(sourced.path()), sourced.path());
    let stopped = every_shell(sourced.path(), &[("STOP", "1")]);
    assert!(
        stopped.contains("order=zprofile file read profile"),
        "{stopped}"
    );
    let ran = every_shell(sourced.path(), &[]);
    assert!(ran.contains("order=zprofile file on read profile"), "{ran}");
}

#[test]
fn a_function_emulated_code_defines_runs_as_zsh_runs_it() {
    let root = fixture();
    let code = "emulate sh -c 'count() { set -- $words; order+=(n$#); }'";
    fs::write(
        root.path().join("sys/zshrc"),
        format!("order+=(zshrc)\nwords='a b'\n{code}\ncount\nset -- $words\norder+=(z$#)\n"),
    )
    .unwrap();
    let built = build(root.path());
    assert!(built.success() && guard(root.path()).exists(), "{built:?}");
    let unread =
        ": count: function defined under another emulation than its call; nothing known after it";
    assert!(built.stderr.contains(unread), "{built:?}");
    for flags in ["-fic", "-filc"] {
        let ran = same(root.path(), flags, &[]);
        assert!(ran.contains("zshrc n2 z1 rc late"), "{ran}");
    }

    // a function named as a builtin is what the code runs; one named as a reserved word is not
    let shadowed = "emulate sh -c 'unset() { order+=(function); }; unset words; unfunction unset; export() { order+=(reserved); }; export late=$words'";
    fs::write(
        root.path().join("sys/zshrc"),
        format!("order+=(zshrc)\nwords='a b'\n{shadowed}\n[[ -n $words ]] && order+=(set)\n"),
    )
    .unwrap();
    let built = build(root.path());
    compiled(&built, root.path());
    assert!(bundle_text(root.path()).contains("[[ -n $words ]] && order+=(set)\n"));
    let ran = same(root.path(), "-fic", &[]);
    assert!(
        ran.contains("order=zshrc function set rc late=a b "),
        "{ran}"
    );
}

#[test]
fn code_emulate_is_given_at_runtime_leaves_the_options_and_nothing_else_known() {
    let root = fixture();
    fs::write(
        root.path().join("sys/zshrc"),
        "order+=(zshrc)\nwords='a b'\nemulate sh -c \"$CODE\"\nfor word in $words; do order+=(out:$word); done\n",
    )
    .unwrap();
    let built = build(root.path());
    assert!(
        built.stderr.contains(
            "a command or eval the build cannot read may return; global startup files left to zsh"
        ),
        "{built:?}"
    );
    assert!(!guard(root.path()).exists());
    let code = "words='c d'; setopt sh_word_split";
    let ran = same(root.path(), "-fic", &[("CODE", code)]);
    assert!(ran.contains("order=zshrc out:c d rc"), "{ran}");
    let ran = same(root.path(), "-fic", &[]);
    assert!(ran.contains("order=zshrc out:a b rc"), "{ran}");
    let returned = same(root.path(), "-fic", &[("CODE", "return 3")]);
    assert!(returned.contains("order=zshrc rc"), "{returned}");

    fs::write(
        root.path().join("zsh/part.zsh"),
        "seen=1\nemulate sh -c \"$CODE\"\nfor word in $words; do order+=(out:$word); done\n",
    )
    .unwrap();
    fs::write(
        root.path().join("sys/zshrc"),
        "order+=(zshrc)\nwords='a b'\n",
    )
    .unwrap();
    append(&root.path().join("zsh/rc.zsh"), "source $CONF/part.zsh\n");
    let built = build(root.path());
    assert!(
        built
            .stderr
            .contains(": emulate: CODE unknown; nothing known after it"),
        "{built:?}"
    );
    let ran = same(root.path(), "-fic", &[("CODE", code)]);
    assert!(ran.contains("order=zshrc rc out:c d"), "{ran}");
    let returned = same(root.path(), "-fic", &[("CODE", "return 3")]);
    assert!(returned.contains("order=zshrc rc late"), "{returned}");
}

#[test]
fn text_zsh_reads_otherwise_under_the_emulation_is_not_followed() {
    let root = emulated(
        "first=1\n{ print -r -- braces }\nalias hello='print -r -- hi'\n",
        &[],
    );
    append(&root.path().join("zsh/rc.zsh"), "hello\n");
    let built = build(root.path());
    let profile = root.path().join("etc/profile");
    assert!(
        built.stderr.contains(&format!(
            "{}: zsh reads it otherwise under the emulation in effect; left to runtime\n",
            profile.display()
        )),
        "{built:?}"
    );
    assert!(
        built.stderr.contains(&format!(
            "{}:2: source: text zsh reads otherwise under the emulation in effect; nothing known after it\n",
            root.path().join("sys/zprofile").display()
        )),
        "{built:?}"
    );
    assert!(guard(root.path()).exists());
    for flags in ["-filc", "-fic"] {
        assert!(!same(root.path(), flags, &[]).contains("hi\n"));
    }
}

#[test]
fn a_function_that_sets_an_emulation_for_itself_has_its_files_read_under_it() {
    let root = fixture();
    let part = root.path().join("zsh/part.sh");
    fs::write(
        &part,
        "first=1\n{ print -r -- braces }\nalias hello='print -r -- hi'\n",
    )
    .unwrap();
    append(
        &root.path().join("zsh/rc.zsh"),
        "read_part() { emulate -L sh; source $CONF/part.sh }\nread_part\nunset -f read_part\nhello\norder+=(end)\n",
    );
    let built = build(root.path());
    assert!(built.success(), "{built:?}");
    assert!(
        built.stderr.contains(&format!(
            "{}: zsh reads it otherwise under the emulation in effect; left to runtime\n",
            part.display()
        )),
        "{built:?}"
    );
    let ran = same(root.path(), "-fic", &[]);
    assert!(ran.contains(" rc end ") && !ran.contains("hi\n"), "{ran}");

    fs::write(&part, "first=1\nalias hello='print -r -- hi'\n").unwrap();
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(bundle.contains("source $CONF/part.sh"), "{bundle}");
    assert!(same(root.path(), "-fic", &[]).contains("hi\n"));
}

#[test]
fn an_assignment_in_front_of_a_command_may_stay_under_another_emulation() {
    let root = fixture();
    let tests = "[[ -n $kept ]] && order+=(kept)\n[[ -n $special ]] && order+=(special)\n[[ -n $gone ]] && order+=(gone)\n";
    fs::write(
        root.path().join("sys/zshrc"),
        format!("order+=(zshrc)\nemulate sh -c 'keeper() {{ :; }}; kept=1 keeper; special=1 :; gone=1 true'\n{tests}"),
    )
    .unwrap();
    let built = build(root.path());
    compiled(&built, root.path());
    let bundle = bundle_text(root.path());
    assert!(bundle.contains(tests), "{bundle}");
    let ran = same(root.path(), "-fic", &[]);
    assert!(ran.contains("order=zshrc kept special rc"), "{ran}");
}

const FEDORA: &str = r#"PATH="$PATH:$HOME/bin"
export PATH

_src_etc_profile()
{
    #  Make /etc/profile happier, and have possible ~/.zshenv options like
    #  NOMATCH ignored.
    #
    emulate -L ksh

    # source profile
    if [ -f @/etc/profile ]; then
        source @/etc/profile
    fi
}

_src_etc_profile

unset -f _src_etc_profile
words='a b'
for word in $words; do order+=(out:$word); done
"#;

#[test]
fn an_emulation_local_to_a_function_is_compiled_with_the_global_files() {
    let scripts = [(
        "10-split.sh",
        "for word in $words; do order+=(in:$word); done\n",
    )];
    let root = emulated(&format!("words='c d'\n{PROFILE}"), &scripts);
    let placed = FEDORA.replace('@', &root.path().display().to_string());
    fs::write(root.path().join("sys/zprofile"), placed).unwrap();
    let built = build(root.path());
    compiled(&built, root.path());
    let bundle = bundle_text(root.path());
    assert!(bundle.contains("    emulate -L ksh\n"), "{bundle}");
    let login = every_shell(root.path(), &[]);
    assert!(
        login.contains("order=in:c in:d out:a b profile zshrc rc"),
        "{login}"
    );

    // `emulate ksh` sets `local_options` and so ends with the function; `emulate sh` does not
    let ended = FEDORA.replace("emulate -L ksh", "emulate ksh");
    let placed = ended.replace('@', &root.path().display().to_string());
    fs::write(root.path().join("sys/zprofile"), placed).unwrap();
    compiled(&build(root.path()), root.path());
    let login = every_shell(root.path(), &[]);
    assert!(login.contains("order=in:c in:d out:a b profile"), "{login}");

    let outlasting = FEDORA.replace("emulate -L ksh", "emulate sh");
    let placed = outlasting.replace('@', &root.path().display().to_string());
    fs::write(root.path().join("sys/zprofile"), placed).unwrap();
    let built = build(root.path());
    assert!(
        built.stderr.contains(
            "emulate sets another emulation for what zsh reads next; global startup files left to zsh"
        ),
        "{built:?}"
    );
    assert!(!guard(root.path()).exists());
}

#[test]
fn a_global_zshrc_runs_beside_an_emulated_zprofile() {
    let root = emulated(PROFILE, &[("10-tool.sh", "export TOOL_HOME=/emulated\n")]);
    let zshrc = "order+=(zshrc)\nbindkey -e\nbindkey '^[[H' beginning-of-line\nfunction zle-line-init () {\n  emulate -L zsh\n  order+=(init)\n}\nzle -N zle-line-init\nalias ll='print -r -- listed'\n";
    fs::write(root.path().join("sys/zshrc"), zshrc).unwrap();
    append(
        &root.path().join("zsh/rc.zsh"),
        "ll\norder+=(${+functions[zle-line-init]}:${${(f)\"$(bindkey '^[[H')\"}##* })\n",
    );
    let built = build(root.path());
    compiled(&built, root.path());
    for flags in ["-filc", "-fic"] {
        let ran = same(root.path(), flags, &[]);
        assert!(
            ran.contains("listed\n") && ran.contains("zshrc rc 1:beginning-of-line "),
            "{ran}"
        );
    }
}

fn knowing(root: &Path, names: &str) {
    let config = root.join("config.toml");
    let text = fs::read_to_string(&config).unwrap();
    let system = "ambient = [\"HOME\"]\npath_helper_root";
    assert!(text.contains(system));
    let known = format!("ambient = [\"HOME\", {names}]\npath_helper_root");
    fs::write(config, text.replace(system, &known)).unwrap();
}

const LOCALE: &str = r#"if [ -z "$LANG" ]; then
  if [ -n "$XDG_CONFIG_HOME" ] && [ -r "$XDG_CONFIG_HOME/locale.conf" ]; then
    . "$XDG_CONFIG_HOME/locale.conf"
  fi
fi
LANG=${LANG:-C.UTF-8}
export LANG
"#;

#[test]
fn the_note_names_the_file_and_line_the_reading_stops_at() {
    let scripts = [
        ("a.sh", "export TOOL_HOME=/emulated\n"),
        ("B.sh", LOCALE),
        ("c.sh", "alias hello='print -r -- hi'\n"),
    ];
    let root = emulated(PROFILE, &scripts);
    append(&root.path().join("zsh/rc.zsh"), "print -r -- compiled\n");
    let built = build(root.path());
    assert!(built.success() && guard(root.path()).exists(), "{built:?}");
    let stopped = format!(
        "{}:3: .: XDG_CONFIG_HOME unknown; nothing known after it\n",
        root.path().join("etc/profile.d/B.sh").display()
    );
    assert!(built.stderr.contains(&stopped), "{built:?}");
    assert!(!bundle_text(root.path()).contains("\nprint -r -- compiled\n"));
    every_shell(root.path(), &[("LANG", "en_US.UTF-8")]);

    knowing(root.path(), "\"LANG\"");
    let known = Bin::new(env!("CARGO_BIN_EXE_dot-zsh"))
        .arg("--config")
        .arg(root.path().join("config.toml"))
        .home(root.path())
        .env("PATH", search_path(root.path()))
        .env("LANG", "en_US.UTF-8")
        .run();
    assert!(known.success(), "{known:?}");
    assert!(
        !known.stderr.contains("nothing known after it"),
        "{known:?}"
    );
    assert!(bundle_text(root.path()).contains("\nprint -r -- compiled\n"));
    let login = every_shell(root.path(), &[("LANG", "en_US.UTF-8")]);
    assert!(login.contains("compiled\n"), "{login}");
}

#[test]
fn a_file_that_sets_an_emulation_for_what_it_reads_next_stays_as_zsh_reads_it() {
    let root = fixture();
    let part = root.path().join("zsh/part.zsh");
    fs::write(
        root.path().join("zsh/part.sh"),
        "alias hello='print -r -- hi'\nwords='c d'\n",
    )
    .unwrap();
    append(
        &root.path().join("zsh/rc.zsh"),
        "source $CONF/part.zsh\nhello\nfor word in $words; do order+=(out:$word); done\n",
    );
    let window = "order+=(part)\nemulate sh\n. $CONF/part.sh\nfor word in $words; do order+=(in:$word); done\nemulate zsh\n";
    fs::write(&part, window).unwrap();
    let built = build(root.path());
    assert!(built.success() && built.stderr.is_empty(), "{built:?}");
    let bundle = bundle_text(root.path());
    assert!(bundle.contains(&format!("{window}}} always")), "{bundle}");
    assert!(bundle.contains("\nprint -r -- hi\n"), "{bundle}");
    let ran = same(root.path(), "-fic", &[]);
    assert!(
        ran.contains("hi\n") && ran.contains(" rc part in:c in:d out:c d late"),
        "{ran}"
    );

    // the build asks about the file as a whole, so one zsh reads otherwise anywhere stays a file
    let after = format!("{window}{{ print -r -- braces }}\n");
    let within = window.replace("emulate zsh\n", "{ print -r -- braces }\nemulate zsh\n");
    for text in [&after, &within] {
        fs::write(&part, text).unwrap();
        let built = build(root.path());
        let left = format!(
            "{}: zsh reads it otherwise under the emulation in effect; left to runtime\n",
            part.display()
        );
        assert!(built.stderr.contains(&left), "{built:?}");
        let bundle = bundle_text(root.path());
        assert!(bundle.contains("source $CONF/part.zsh") && !bundle.contains("braces"));
    }
    fs::write(&part, after).unwrap();
    assert!(build(root.path()).success());
    let ran = same(root.path(), "-fic", &[]);
    assert!(
        ran.contains("braces\n") && ran.contains(" rc part in:c in:d out:c d late"),
        "{ran}"
    );
}

#[test]
fn files_a_pattern_names_under_another_emulation_are_each_read_once_in_any_order() {
    let scripts = [
        (
            "a.sh",
            "first=${first:-a}\n[ -n \"$from_b\" ] && order+=(a-after-B)\nfrom_a=1\n",
        ),
        (
            "B.sh",
            "first=${first:-B}\n[ -n \"$from_a\" ] && order+=(B-after-a)\nfrom_b=1\n",
        ),
    ];
    let profile = "for script in @/etc/profile.d/*.sh; do\n  test -r \"$script\" && . \"$script\"\ndone\n[ -n \"$from_a$from_b\" ] && order+=(first:$first)\n";
    let root = emulated(profile, &scripts);
    let built = build(root.path());
    assert!(built.success() && guard(root.path()).exists(), "{built:?}");
    assert!(
        !built.stderr.contains("nothing known after it"),
        "{built:?}"
    );
    for locale in ["C", "en_US.UTF-8"] {
        let ran = every_shell(root.path(), &[("LC_ALL", locale)]);
        let first_a = ran.contains("order=zprofile B-after-a first:a read");
        let first_b = ran.contains("order=zprofile a-after-B first:B read");
        assert!(first_a != first_b, "{locale}: {ran}");
    }

    fs::remove_file(root.path().join("etc/profile.d/a.sh")).unwrap();
    fs::remove_file(root.path().join("etc/profile.d/B.sh")).unwrap();
    assert!(build(root.path()).success());
    let ran = every_shell(root.path(), &[]);
    assert!(ran.contains("order=zprofile read profile"), "{ran}");
}
