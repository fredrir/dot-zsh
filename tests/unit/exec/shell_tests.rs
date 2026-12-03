use std::ffi::OsString;

use super::*;

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .status()
        .is_ok_and(|status| status.success())
}

fn gone(pid: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    !alive(pid)
}

fn env(home: &Path) -> Vars {
    Vars::from([
        (OsString::from("HOME"), home.as_os_str().to_owned()),
        (OsString::from("PATH"), OsString::from(PATH)),
    ])
}

fn zsh() -> PathBuf {
    crate::verify::shell_path(&crate::build::Environment::capture()).unwrap()
}

const LOG: &str = "print -r -- \"$NAME ${ZDOTDIR-unset}\" >> $HOME/log\n";

const AT_PROMPT: &str = "precmd() {\n\
    print -r -- \"prompt ${ZDOTDIR-unset} $options[globalrcs]\" >> $HOME/log\n\
    print -r -- dump >| @DUMP@\n\
    builtin kill -KILL $$\n\
    }\n";

fn logging(path: &Path, extra: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let name = path.file_name().unwrap().to_string_lossy().replace('.', "");
    std::fs::write(path, format!("NAME={name}\n{LOG}{extra}")).unwrap();
}

#[test]
fn a_shell_blocked_on_its_terminal_is_killed_at_the_timeout() {
    let home = tempfile::tempdir().unwrap();
    let reader = home.path().join("reader.pid");
    std::fs::write(
        home.path().join(".zshrc"),
        "sh -c 'echo $$ > \"$1\"; exec cat' sh \"$HOME/reader.pid\"\n",
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let zsh = zsh();
    let started = Instant::now();

    let launch = Launch {
        zsh: &zsh,
        startup_dir: home.path(),
        system_dir: home.path(),
        compdump: None,
        kept: None,
        env: env(home.path()),
    };
    let error = run(
        &launch,
        scratch.path(),
        &Startup::Sources,
        "",
        Duration::from_millis(500),
    )
    .unwrap_err();

    assert_eq!(error.to_string(), "sources: timed out after 500ms");
    assert!(started.elapsed() < Duration::from_secs(10));
    let pid = std::fs::read_to_string(&reader).unwrap();
    let pid = pid.trim();
    assert!(gone(pid), "reader {pid} outlived its shell");
}

#[test]
fn background_jobs_end_with_their_shell() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".zshrc"),
        "sh -c 'echo $$ > \"$1\"; exec sleep 300' sh \"$HOME/job.pid\" &!\n\
         sh -c 'echo $$ > \"$1\"; exec sleep 300' sh \"$HOME/bg.pid\" &\n",
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let zsh = zsh();
    let launch = Launch {
        zsh: &zsh,
        startup_dir: home.path(),
        system_dir: home.path(),
        compdump: None,
        kept: None,
        env: env(home.path()),
    };
    let hook = "while [[ ! -s $HOME/job.pid || ! -s $HOME/bg.pid ]]; do sleep 0.05; done\n\
                print -r -- dump >| @DUMP@\n\
                builtin kill -KILL $$\n";
    let dump = run(&launch, scratch.path(), &Startup::Sources, hook, TIMEOUT).unwrap();

    assert_eq!(dump, b"dump\n");
    for file in ["job.pid", "bg.pid"] {
        let pid = std::fs::read_to_string(home.path().join(file)).unwrap();
        let pid = pid.trim();
        assert!(gone(pid), "{file} {pid} outlived its shell");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_daemon_that_leaves_the_session_ends_with_its_shell() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".zshrc"),
        "perl -MPOSIX -e 'fork and exit; setsid; fork and exit; \
         open my $f, \">\", \"$ENV{HOME}/daemon.pid\"; print $f \"$$\\n\"; close $f; \
         exec \"sleep\", \"300\"'\n",
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let zsh = zsh();
    let launch = Launch {
        zsh: &zsh,
        startup_dir: home.path(),
        system_dir: home.path(),
        compdump: None,
        kept: None,
        env: env(home.path()),
    };
    let hook = "while [[ ! -s $HOME/daemon.pid ]]; do sleep 0.05; done\n\
                print -r -- dump >| @DUMP@\n\
                builtin kill -KILL $$\n";
    run(&launch, scratch.path(), &Startup::Sources, hook, TIMEOUT).unwrap();

    let pid = std::fs::read_to_string(home.path().join("daemon.pid")).unwrap();
    let pid = pid.trim();
    assert!(gone(pid), "daemon {pid} outlived its shell");
}

#[test]
fn errors_preparing_the_startup_files_name_the_shell() {
    let scratch = tempfile::tempdir().unwrap();
    let zsh = zsh();
    let launch = Launch {
        zsh: &zsh,
        startup_dir: scratch.path(),
        system_dir: scratch.path(),
        compdump: None,
        kept: None,
        env: Vars::new(),
    };
    let error = run(&launch, scratch.path(), &Startup::Sources, "", TIMEOUT).unwrap_err();
    assert_eq!(error.to_string(), "sources: HOME is not set");

    let blocked = scratch.path().join("blocked");
    std::fs::write(&blocked, "").unwrap();
    let launch = Launch {
        env: env(scratch.path()),
        ..launch
    };
    let error = run(&launch, &blocked, &Startup::Bundle(&[], None), "", TIMEOUT).unwrap_err();
    assert!(
        error.to_string().starts_with(&format!(
            "bundle: {}: create: ",
            blocked.join("zdotdir").display()
        )),
        "{error}"
    );
}

#[test]
fn each_startup_file_sees_the_zdotdir_of_a_login_shell() {
    let home = tempfile::tempdir().unwrap();
    let zdotdir = home.path().join("zdot");
    let system = home.path().join("etc");
    logging(&home.path().join(".zshenv"), "export ZDOTDIR=$HOME/zdot\n");
    for file in [".zprofile", ".zshrc", ".zlogin"] {
        logging(&zdotdir.join(file), "");
    }
    for file in ["zprofile", "zshrc", "zlogin"] {
        logging(&system.join(file), "");
    }
    let scratch = tempfile::tempdir().unwrap();
    let zsh = zsh();
    let launch = Launch {
        zsh: &zsh,
        startup_dir: &zdotdir,
        system_dir: &system,
        compdump: None,
        kept: None,
        env: env(home.path()),
    };
    let log = home.path().join("log");
    let z = zdotdir.display();

    run(
        &launch,
        scratch.path(),
        &Startup::Sources,
        AT_PROMPT,
        TIMEOUT,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        format!(
            "zshenv unset\nzprofile {z}\nzprofile {z}\nzshrc {z}\nzshrc {z}\n\
             zlogin {z}\nzlogin {z}\nprompt {z} on\n"
        )
    );

    std::fs::remove_file(home.path().join(".zshenv")).unwrap();
    logging(&zdotdir.join(".zshenv"), "setopt no_global_rcs\n");
    std::fs::remove_file(&log).unwrap();
    run(
        &launch,
        scratch.path(),
        &Startup::Sources,
        AT_PROMPT,
        TIMEOUT,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        format!("zshenv {z}\nzprofile {z}\nzshrc {z}\nzlogin {z}\nprompt {z} off\n")
    );
}

#[test]
fn compinit_dumps_into_scratch_and_keeps_the_dump_path_it_was_given() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join(".cache")).unwrap();
    std::fs::write(
        home.path().join(".zshrc"),
        "autoload -Uz compinit\ncompinit\nplain=$_comp_dumpfile\n\
         compinit -d $HOME/.cache/dump\ncompinit -C -d $HOME/.cache/dump\n",
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let zsh = zsh();
    let launch = Launch {
        zsh: &zsh,
        startup_dir: home.path(),
        system_dir: home.path(),
        compdump: None,
        kept: None,
        env: env(home.path()),
    };
    let hook = "print -r -- \"$plain $_comp_dumpfile\" >| @DUMP@\nbuiltin kill -KILL $$\n";
    let dump = run(&launch, scratch.path(), &Startup::Sources, hook, TIMEOUT).unwrap();

    let home_dir = home.path().display();
    assert_eq!(
        String::from_utf8(dump).unwrap(),
        format!("{home_dir}/.zcompdump {home_dir}/.cache/dump\n")
    );
    let mut written: Vec<String> = std::fs::read_dir(home.path())
        .unwrap()
        .chain(std::fs::read_dir(home.path().join(".cache")).unwrap())
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    written.sort();
    assert_eq!(written, [".cache", ".zshrc"]);
}
