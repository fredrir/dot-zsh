use super::*;

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_completion_is_staged_under_a_name_compinit_skips() {
    let dir = tempfile::tempdir().unwrap();
    let staged = staging(&dir.path().join("_gen"), ".tmp").unwrap();
    let name = staged.path().file_name().unwrap().to_string_lossy();
    assert!(
        name.starts_with("._gen.") && name.ends_with(".tmp"),
        "{name}"
    );
    drop(staged);
    assert_eq!(names(dir.path()), Vec::<String>::new());
}

#[test]
fn a_failed_write_leaves_only_what_was_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("_gen");
    std::fs::create_dir_all(path.join("occupied")).unwrap();
    assert!(write_atomic(&path, "#compdef gen\n").is_err());
    assert_eq!(names(dir.path()), ["_gen"]);
    write_atomic(&dir.path().join("_other"), "#compdef other\n").unwrap();
    assert_eq!(names(dir.path()), ["_gen", "_other"]);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("_other")).unwrap(),
        "#compdef other\n"
    );
}
