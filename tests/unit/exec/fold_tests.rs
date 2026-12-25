use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::symlink;

use super::*;

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(ToString::to_string).collect()
}

// a program the cache keeps: a binary, under a name of its own
fn folder(root: &Path, allowed: &[&[&str]]) -> (Folder, State) {
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    symlink("/bin/echo", bin.join("tool")).unwrap();
    let caller: Vars = [(OsString::from("HOME"), OsString::from(root))].into();
    let folder = Folder::new(
        allowed.iter().map(|words| argv(words)).collect(),
        Duration::from_secs(10),
        Cache::load(root.join("commands.json")),
        Inherited::new(&caller),
    );
    (
        folder,
        State::new(BTreeMap::new(), "host".into(), vec![bin]),
    )
}

fn kept(root: &Path, folder: &Folder) -> Vec<Vec<String>> {
    folder.cache.save().unwrap();
    let text = fs::read_to_string(root.join("commands.json")).unwrap_or("[]".to_string());
    let entries: serde_json::Value = serde_json::from_str(&text).unwrap();
    let mut kept: Vec<Vec<String>> = entries
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| serde_json::from_value(entry["key"]["argv"].clone()).unwrap())
        .collect();
    kept.sort();
    kept
}

#[test]
fn a_yes_on_the_form_is_kept_and_the_output_it_read_is_not() {
    let root = tempfile::tempdir().unwrap();
    let (mut folder, state) = folder(root.path(), &[]);
    let said = argv(&["tool", "hello"]);
    let (printed, trace) =
        observe::record(|| folder.prints(&said, &state, |output| output == "hello\n"));
    assert!(printed && !trace.volatile);
    assert_eq!(kept(root.path(), &folder), [argv(&[FORM, "tool", "hello"])]);

    let (mut folder, state) = (
        Folder {
            runs: BTreeMap::new(),
            ..folder
        },
        state,
    );
    let (printed, trace) = observe::record(|| folder.prints(&said, &state, |_| false));
    assert!(printed && !trace.volatile);
}

#[test]
fn a_no_on_the_form_is_asked_again_and_leaves_no_record() {
    let root = tempfile::tempdir().unwrap();
    let (mut folder, state) = folder(root.path(), &[]);
    let said = argv(&["tool", "hello"]);
    let (printed, trace) = observe::record(|| folder.prints(&said, &state, |_| false));
    assert!(!printed && trace.volatile);
    assert!(kept(root.path(), &folder).is_empty());
    assert!(!folder.prints(&argv(&["missing"]), &state, |_| true));
}

#[test]
fn a_run_the_form_check_did_not_keep_is_not_handed_to_one_that_keeps() {
    let root = tempfile::tempdir().unwrap();
    let (mut folder, state) = folder(root.path(), &[]);
    let said = argv(&["tool", "hello"]);
    assert!(folder.prints(&said, &state, |output| output == "hello\n"));
    assert_eq!(
        folder.run(&said, &state).unwrap(),
        Ok("hello\n".to_string())
    );
    assert_eq!(kept(root.path(), &folder).len(), 1);

    let (output, trace) = observe::record(|| folder.run_cached(&said, &state));
    assert_eq!(output.unwrap(), Ok("hello\n".to_string()));
    assert!(!trace.volatile);
    assert_eq!(
        kept(root.path(), &folder),
        [argv(&[FORM, "tool", "hello"]), said.clone()]
    );
    assert_eq!(
        folder.run(&said, &state).unwrap(),
        Ok("hello\n".to_string())
    );
}
