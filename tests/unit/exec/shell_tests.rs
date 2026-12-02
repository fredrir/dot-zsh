use super::*;

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .status()
        .is_ok_and(|status| status.success())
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
    let env = BTreeMap::from([
        (OsString::from("HOME"), home.path().as_os_str().to_owned()),
        (OsString::from("PATH"), OsString::from(PATH)),
    ]);
    let zsh = crate::verify::shell_path(&crate::build::Environment::capture()).unwrap();
    let started = Instant::now();

    let error = run(
        &zsh,
        scratch.path(),
        &env,
        &Startup::Sources,
        "",
        Duration::from_millis(500),
    )
    .unwrap_err();

    assert_eq!(error.to_string(), "sources: timed out after 500ms");
    assert!(started.elapsed() < Duration::from_secs(10));
    let pid = std::fs::read_to_string(&reader).unwrap();
    let pid = pid.trim();
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive(pid), "reader {pid} outlived its shell");
}
