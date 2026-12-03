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
    let staging = dir.path().join(format!("._gen.{}.tmp", std::process::id()));
    std::fs::create_dir(&staging).unwrap();
    let error = write_atomic(&dir.path().join("_gen"), "#compdef gen\n").unwrap_err();
    assert!(
        matches!(&error, Error::Io { path, .. } if *path == staging),
        "{error}"
    );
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
}
