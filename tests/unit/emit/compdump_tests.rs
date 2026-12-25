use super::*;

fn dump(dir: &Path, count: usize, functions: &[&str], revision: &str) -> PathBuf {
    let path = dir.join(".zcompdump-host-5.9");
    let text = format!(
        "#files: {count}\tversion: 5.9\n\n_comps=(\n)\n\nautoload -Uz {} \\\n            _tail\nautoload -Uz +X _call_program\n\n#omz revision: {revision}\n",
        functions.join(" ")
    );
    fs::write(&path, text).unwrap();
    path
}

fn setup(files: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let completions = root.path().join("completions");
    fs::create_dir_all(&completions).unwrap();
    for file in files {
        fs::write(completions.join(file), "#compdef x\n").unwrap();
    }
    fs::write(
        root.path().join(".zcompdump-host-5.9.fpath"),
        format!(
            "1\n5.9 use 501 501 20 me host\n'' 0\n{}\n\n/missing\n\n\n\n\n\n{}\n\n\n\n1-1\n\nend\n",
            completions.display(),
            files.len()
        ),
    )
    .unwrap();
    (root, completions)
}

const WILD: char = '\u{1}';

fn place(dir: &Path, name: &str) -> Place {
    Place::of(&format!("{}/{name}", dir.display()), WILD).unwrap()
}

// oh-my-zsh's dump, its host and version unknown, and compinit's own
fn places(dir: &Path) -> Vec<Place> {
    vec![
        place(dir, ".zcompdump-\u{1}-\u{1}"),
        place(dir, ".zcompdump"),
    ]
}

fn refresh(
    dir: &Path,
    omz: Option<&Path>,
    rebound: &[&Path],
    dry_run: bool,
) -> Result<Vec<PathBuf>> {
    let refresh = stale(&places(dir), &host(), omz, rebound);
    if !dry_run {
        refresh.apply()?;
    }
    Ok(refresh.dumps().to_vec())
}

#[test]
fn a_dump_matching_its_functions_is_kept() {
    let (root, _) = setup(&["_a", "_tail", "_call_program", "_a.zwc", "_b~", "x"]);
    let path = dump(root.path(), 3, &["_a"], "abc");
    assert!(refresh(root.path(), None, &[], false).unwrap().is_empty());
    assert!(path.is_file());
}

#[test]
fn an_added_completion_file_refreshes_the_dump() {
    let (root, completions) = setup(&["_a", "_tail", "_call_program"]);
    let path = dump(root.path(), 3, &["_a"], "abc");
    fs::write(completions.join("_new"), "").unwrap();
    fs::write(root.path().join(".zcompdump-host-5.9.zwc"), "").unwrap();
    let code = root.path().join(".zcompdump-host-5.9.fpath.17-4");
    let compiled = root.path().join(".zcompdump-host-5.9.fpath.17-4.zwc");
    fs::write(&code, "").unwrap();
    fs::write(&compiled, "").unwrap();
    assert_eq!(
        refresh(root.path(), None, &[], true).unwrap(),
        vec![path.clone()]
    );
    assert!(code.is_file() && compiled.is_file());
    assert_eq!(
        refresh(root.path(), None, &[], false).unwrap(),
        vec![path.clone()]
    );
    assert!(!path.exists());
    assert!(!root.path().join(".zcompdump-host-5.9.zwc").exists());
    assert!(!root.path().join(".zcompdump-host-5.9.fpath").exists());
    assert!(!code.exists() && !compiled.exists());
}

#[test]
fn a_renamed_function_refreshes_the_dump() {
    let (root, _) = setup(&["_renamed", "_tail", "_call_program"]);
    dump(root.path(), 3, &["_a"], "abc");
    assert_eq!(refresh(root.path(), None, &[], true).unwrap().len(), 1);
    assert!(root.path().join(".zcompdump-host-5.9").is_file());
}

#[test]
fn a_dump_reading_a_rebound_directory_is_refreshed() {
    let (root, completions) = setup(&["_a", "_tail", "_call_program"]);
    dump(root.path(), 3, &["_a"], "abc");
    let elsewhere = root.path().join("elsewhere");
    assert!(
        refresh(root.path(), None, &[&elsewhere], true)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        refresh(root.path(), None, &[&completions], true)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_new_oh_my_zsh_revision_refreshes_the_dump() {
    let (root, _) = setup(&["_a", "_tail", "_call_program"]);
    dump(root.path(), 3, &["_a"], "abc");
    let omz = root.path().join("omz");
    fs::create_dir_all(omz.join(".git/refs/heads")).unwrap();
    fs::write(omz.join(".git/HEAD"), "ref: refs/heads/master\n").unwrap();
    fs::write(omz.join(".git/refs/heads/master"), "abc\n").unwrap();
    assert!(
        refresh(root.path(), Some(&omz), &[], true)
            .unwrap()
            .is_empty()
    );
    fs::write(omz.join(".git/refs/heads/master"), "def\n").unwrap();
    assert_eq!(
        refresh(root.path(), Some(&omz), &[], true).unwrap().len(),
        1
    );
}

#[test]
fn a_stamp_without_its_dump_is_removed_quietly() {
    let (root, _) = setup(&["_a"]);
    assert!(refresh(root.path(), None, &[], false).unwrap().is_empty());
    assert!(!root.path().join(".zcompdump-host-5.9.fpath").exists());
}

fn host() -> String {
    nix::unistd::gethostname()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn aged(path: &Path, age: Duration) {
    fs::write(path, "").unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - age)
        .unwrap();
}

#[test]
fn staging_files_compdump_left_behind_are_removed() {
    let root = tempfile::tempdir().unwrap();
    let host = host();
    let old = Duration::from_secs(600);
    let left = root.path().join(format!(".zcompdump-host-5.9.{host}.123"));
    let default = root.path().join(format!(".zcompdump.{host}.45"));
    let writing = root.path().join(format!(".zcompdump-host-5.9.{host}.678"));
    let elsewhere = root.path().join(".zcompdump-host-5.9.otherhost.123");
    let release = root.path().join(".zcompdump-host-5.8.1");
    aged(&left, old);
    aged(&default, old);
    aged(&writing, Duration::ZERO);
    aged(&elsewhere, old);
    aged(&release, old);

    refresh(root.path(), None, &[], true).unwrap();
    assert!(left.exists());

    refresh(root.path(), None, &[], false).unwrap();
    assert!(!left.exists());
    assert!(!default.exists());
    assert!(writing.exists());
    assert!(elsewhere.exists());
    assert!(release.exists());
}

#[test]
fn a_place_is_a_known_directory_and_a_name_known_at_least_in_part() {
    let name = |path: &str| Place::of(path, WILD).map(|place| (place.dir, place.name));
    let known = |dir: &str, name: &str| Some((PathBuf::from(dir), name.to_string()));
    assert_eq!(name("/home/.zcompdump"), known("/home", ".zcompdump"));
    assert_eq!(name("/dump"), known("/", "dump"));
    assert_eq!(
        name("/cache/.zcompdump-\u{1}-5.9"),
        known("/cache", ".zcompdump-*-5.9")
    );
    assert_eq!(name("/cache/dump[1]*"), known("/cache", "dump[[]1[]][*]"));
    assert_eq!(name("/cache/\u{1}"), None);
    assert_eq!(name("/cache/\u{1}\u{1}"), None);
    assert_eq!(name("/cache/"), None);
    assert_eq!(name("/\u{1}/.zcompdump"), None);
    assert_eq!(name("cache/.zcompdump"), None);
    assert_eq!(name("\u{1}"), None);
    assert_eq!(name(""), None);
}

#[test]
fn only_a_dump_its_place_names_is_looked_at() {
    let (root, completions) = setup(&["_a", "_tail", "_call_program"]);
    let path = dump(root.path(), 3, &["_a"], "abc");
    fs::write(completions.join("_new"), "").unwrap();
    let stale = |name: &str| {
        super::stale(&[place(root.path(), name)], "", None, &[])
            .dumps()
            .to_vec()
    };
    assert!(stale(".zcompdump").is_empty());
    assert!(stale(".zcompdump-other-\u{1}").is_empty());
    assert!(stale(".zcompdump-host-5.\u{1}.fpath").is_empty());
    assert_eq!(stale(".zcompdump-host-5.9"), vec![path.clone()]);
    assert_eq!(stale(".zcompdump-\u{1}"), vec![path.clone()]);
    let elsewhere = place(&root.path().join("elsewhere"), ".zcompdump-host-5.9");
    assert!(super::stale(&[elsewhere], "", None, &[]).dumps().is_empty());
    let twice = [
        place(root.path(), ".zcompdump-host-5.9"),
        place(root.path(), ".zcompdump-\u{1}"),
    ];
    assert_eq!(super::stale(&twice, "", None, &[]).dumps(), [path]);
}

#[test]
fn the_current_dump_is_the_one_stamped_last_among_the_places() {
    let root = tempfile::tempdir().unwrap();
    let (cache, home) = (root.path().join("cache"), root.path().join("home"));
    let stamped = |dir: &Path, name: &str, age: u64| {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(name), "").unwrap();
        aged(&stamp(&dir.join(name)), Duration::from_secs(age));
        dir.join(name)
    };
    let older = stamped(&cache, "dump-a-5.9", 60);
    let newer = stamped(&cache, "dump-b-5.9", 30);
    let newest = stamped(&home, ".zcompdump", 10);
    aged(&stamp(&cache.join("dump-c-5.9")), Duration::ZERO);
    aged(&cache.join("unstamped-5.9"), Duration::ZERO);

    let wild = place(&cache, "dump-\u{1}-5.9");
    assert_eq!(current(&[]), None);
    assert_eq!(current(&[place(&cache, "dump-a-5.9")]), Some(older));
    assert_eq!(current(std::slice::from_ref(&wild)), Some(newer));
    assert_eq!(current(&[place(&cache, "unstamped-\u{1}")]), None);
    assert_eq!(current(&[wild, place(&home, ".zcompdump")]), Some(newest));
}
