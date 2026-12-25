use std::ffi::OsString;
use std::fs;

use super::*;

fn built() -> Vec<Built> {
    vec![Built {
        name: "zshrc".to_string(),
        path: PathBuf::from("/out/zshrc.zsh"),
        changed: true,
        inlined: 3,
        folded: 2,
        deferred: 1,
        warnings: vec!["a warning".to_string()],
        skipped: vec!["a note".to_string()],
        system: Some(true),
        refreshed: vec![PathBuf::from("/home/.zcompdump")],
    }]
}

fn ran() -> Ran {
    Ran {
        built: built(),
        dumps: Place::of("/home/.zcompdump-\u{1}", '\u{1}')
            .into_iter()
            .collect(),
        settled: true,
    }
}

fn environment(value: &str) -> Environment {
    Environment::new(
        [(OsString::from("NAME"), OsString::from(value))],
        Ok("host".into()),
    )
}

fn recorded(source: &Path, environment: &Environment) -> Trace {
    observe::record(|| {
        observe::read(source).unwrap();
        environment.var_os("NAME");
    })
    .1
}

fn printed(built: &[Built]) -> String {
    serde_json::to_string(built).unwrap()
}

#[test]
fn a_record_gives_back_what_a_build_would_print_while_its_answers_hold() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("rc.zsh");
    fs::write(&source, "one").unwrap();
    let before = environment("value");
    save(root.path(), None, recorded(&source, &before), &ran());

    let unchanged: Vec<Built> = built().iter().map(Built::unchanged).collect();
    assert!(!unchanged[0].changed && unchanged[0].refreshed.is_empty());
    let current = current(root.path(), None, &before).unwrap();
    assert_eq!(printed(&current.built), printed(&unchanged));
    assert_eq!(current.dumps, ran().dumps);

    assert!(super::current(root.path(), None, &environment("other")).is_none());
    assert!(super::current(root.path(), Some(Path::new("config.toml")), &before).is_none());
    fs::write(&source, "two").unwrap();
    assert!(super::current(root.path(), None, &before).is_none());
    fs::write(&source, "one").unwrap();
    assert!(super::current(root.path(), None, &before).is_some());
}

#[test]
fn a_record_from_another_program_or_version_is_not_trusted() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("rc.zsh");
    fs::write(&source, "one").unwrap();
    let environment = environment("value");
    save(root.path(), None, recorded(&source, &environment), &ran());
    let file = root.path().join(FILE);
    let text = fs::read_to_string(&file).unwrap();
    let record: serde_json::Value = serde_json::from_str(&text).unwrap();

    let mut version = record.clone();
    version["version"] = "0.0.0-other".into();
    fs::write(&file, version.to_string()).unwrap();
    assert!(current(root.path(), None, &environment).is_none());

    let mut program = record.clone();
    program["program"][1]["len"] = 1.into();
    fs::write(&file, program.to_string()).unwrap();
    assert!(current(root.path(), None, &environment).is_none());

    fs::write(&file, &text[..text.len() / 2]).unwrap();
    assert!(current(root.path(), None, &environment).is_none());
    fs::write(&file, &text).unwrap();
    assert!(current(root.path(), None, &environment).is_some());
}

#[test]
fn a_volatile_record_is_not_saved_and_forgetting_one_removes_it() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("rc.zsh");
    fs::write(&source, "one").unwrap();
    let environment = environment("value");
    let mut trace = recorded(&source, &environment);
    trace.volatile = true;
    save(root.path(), None, trace, &ran());
    assert!(!root.path().join(FILE).exists());

    save(root.path(), None, recorded(&source, &environment), &ran());
    assert!(root.path().join(FILE).exists());
    forget(root.path());
    assert!(!root.path().join(FILE).exists());
    forget(root.path());
    assert!(current(root.path(), None, &environment).is_none());
}
