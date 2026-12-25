use std::fs;

use super::*;

fn repository(head: &str) -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let git = root.path().join(".git");
    fs::create_dir_all(git.join("refs/heads")).unwrap();
    fs::write(git.join("HEAD"), head).unwrap();
    (root, git)
}

#[test]
fn head_names_a_branch_loose_or_packed_or_a_detached_commit() {
    let (_root, git) = repository("ref: refs/heads/main\n");
    assert_eq!(revision(&git), None);
    fs::write(
        git.join("packed-refs"),
        "# pack-refs with: peeled fully-peeled sorted\n\
         111 refs/heads/x/refs/heads/main\n\
         222 refs/heads/main\n\
         ^333\n",
    )
    .unwrap();
    assert_eq!(revision(&git).as_deref(), Some("222"));
    fs::write(git.join("refs/heads/main"), "444\n").unwrap();
    assert_eq!(revision(&git).as_deref(), Some("444"));
    fs::write(git.join("HEAD"), "555\n").unwrap();
    assert_eq!(revision(&git).as_deref(), Some("555"));
}

#[test]
fn the_nearest_git_directory_holds_a_path() {
    let (root, git) = repository("ref: refs/heads/main\n");
    let nested = root.path().join("a/b");
    fs::create_dir_all(&nested).unwrap();
    assert_eq!(dir(&nested), Some(git.clone()));
    assert_eq!(dir(root.path()), Some(git));

    let worktree = root.path().join("a");
    fs::write(worktree.join(".git"), "gitdir: /elsewhere\n").unwrap();
    assert_eq!(dir(&nested), None);
    fs::write(worktree.join(".git"), "").unwrap();
    assert_eq!(dir(&nested), None);
}

#[test]
fn a_git_file_naming_a_git_directory_is_a_checkout_of_its_own() {
    let (root, git) = repository("ref: refs/heads/main\n");
    let modules = git.join("modules/sub");
    fs::create_dir_all(&modules).unwrap();
    let sub = root.path().join("sub");
    fs::create_dir_all(sub.join("lib")).unwrap();
    fs::write(sub.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
    assert_eq!(dir(&sub.join("lib")), Some(sub.join("../.git/modules/sub")));
    assert_eq!(dir(root.path()), Some(git));

    let linked = tempfile::tempdir().unwrap();
    fs::write(
        linked.path().join(".git"),
        format!("gitdir: {}\r\n", modules.display()),
    )
    .unwrap();
    assert_eq!(dir(linked.path()), Some(modules));
}

#[test]
fn a_linked_worktree_reads_branches_from_the_common_directory() {
    let (_root, git) = repository("ref: refs/heads/main\n");
    let worktree = git.join("worktrees/feature");
    fs::create_dir_all(&worktree).unwrap();
    fs::write(worktree.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
    fs::write(worktree.join("commondir"), "../..\n").unwrap();
    assert_eq!(revision(&worktree), None);
    fs::write(git.join("packed-refs"), "111 refs/heads/feature\n").unwrap();
    assert_eq!(revision(&worktree).as_deref(), Some("111"));
    fs::write(git.join("refs/heads/feature"), "222\n").unwrap();
    assert_eq!(revision(&worktree).as_deref(), Some("222"));
}
