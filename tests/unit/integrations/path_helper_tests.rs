use super::*;

fn tree_pairs(entries: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (path, contents) in entries {
        let target = root.path().join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, contents).unwrap();
    }
    root
}

fn names(values: &[&str]) -> Vec<String> {
    values.iter().map(ToString::to_string).collect()
}

#[test]
fn only_path_helper_in_sh_style_is_emulated() {
    assert!(emulates(&names(&["/usr/libexec/path_helper", "-s"])));
    assert!(emulates(&names(&["path_helper", "-s"])));
    assert!(!emulates(&names(&["path_helper", "-c"])));
    assert!(!emulates(&names(&["path_helper"])));
    assert!(!emulates(&names(&["locale", "-s"])));
}

#[test]
fn names_sort_by_numeric_prefix_then_bytes() {
    let mut sorted = names(&[
        "homebrew",
        "100-rvictl",
        "10-pmk",
        "9-x",
        "10-cryptex",
        "Zed",
    ]);
    sort_names(&mut sorted).unwrap();
    assert_eq!(
        sorted,
        names(&[
            "9-x",
            "10-cryptex",
            "10-pmk",
            "100-rvictl",
            "Zed",
            "homebrew"
        ])
    );
}

#[test]
fn names_path_helper_orders_ambiguously_are_refused() {
    assert!(sort_names(&mut names(&["1a", "01a"])).is_err());
    assert!(sort_names(&mut names(&["+5", ","])).is_err());
    assert!(sort_names(&mut names(&[" 5"])).is_err());
}

#[test]
fn entries_are_read_in_order_once_each() {
    let root = tree_pairs(&[
        ("etc/paths", "/usr/bin\n\n/bin\n"),
        ("etc/paths.d/10-b", "/b\n/usr/bin\n"),
        ("etc/paths.d/9-a", "/a"),
        ("etc/paths.d/sub/ignored", "/sub\n"),
        ("etc/manpaths", "/usr/share/man\n"),
    ]);
    std::os::unix::fs::symlink("/etc/paths", root.path().join("etc/paths.d/link")).unwrap();
    let helper = PathHelper::load(root.path().to_str().unwrap()).unwrap();
    assert_eq!(helper.path, names(&["/usr/bin", "/bin", "/a", "/b"]));
    assert_eq!(helper.manpath, names(&["/usr/share/man"]));
    assert!(
        helper
            .sources
            .contains(&root.path().join("etc/paths.d/9-a"))
    );
    assert!(
        !helper
            .sources
            .contains(&root.path().join("etc/paths.d/link"))
    );
}

#[test]
fn absent_data_is_empty() {
    let root = tempfile::tempdir().unwrap();
    let helper = PathHelper::load(root.path().to_str().unwrap()).unwrap();
    assert!(helper.path.is_empty() && helper.manpath.is_empty());
    std::fs::write(root.path().join("etc"), "").unwrap();
    assert!(PathHelper::load(root.path().to_str().unwrap()).is_ok());
}

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn present_data_that_cannot_be_read_is_unreadable() {
    let root = tree_pairs(&[("etc/paths", "/usr/bin\n"), ("etc/paths.d/10-a", "/a\n")]);
    let load = || PathHelper::load(root.path().to_str().unwrap());
    for (path, mode) in [
        ("etc/paths.d/10-a", 0o000),
        ("etc/paths.d", 0o000),
        ("etc", 0o600),
    ] {
        let path = root.path().join(path);
        set_mode(&path, mode);
        let unreadable = load();
        set_mode(&path, 0o700);
        assert!(
            matches!(&unreadable, Err(Declined::Unreadable { path: at, .. }) if at.starts_with(&path)),
            "{path:?}: {unreadable:?}"
        );
    }
    assert!(load().is_ok());
}

#[test]
fn entries_eval_would_reinterpret_are_refused() {
    for entry in ["/a b", "/a$b", "/a:b", "/a\"b"] {
        let root = tree_pairs(&[("etc/paths", entry)]);
        assert!(
            PathHelper::load(root.path().to_str().unwrap()).is_err(),
            "{entry}"
        );
    }
}

#[test]
fn the_emulation_parses_and_keeps_the_original_as_fallback() {
    let helper = PathHelper {
        path: names(&["/usr/bin"]),
        manpath: Vec::new(),
        sources: Vec::new(),
    };
    let code = helper.code("eval `/usr/libexec/path_helper -s`\n");
    assert!(crate::syntax::script::parse(&code).is_ok(), "{code}");
    assert!(
        code.contains("\neval `/usr/libexec/path_helper -s`\nelse\n"),
        "{code}"
    );
    assert!(code.contains("entries=(/usr/bin)\n"), "{code}");
}
