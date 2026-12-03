use crate::eval::state::State;
use crate::exec::shell;

use super::*;

fn environment(pairs: &[(&str, &str)]) -> Environment {
    Environment::new(
        pairs
            .iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value))),
        Ok("host".into()),
    )
}

#[test]
fn the_first_of_duplicate_entries_wins_for_the_build_and_verify() {
    let environment = environment(&[
        ("LANG", "en_US.UTF-8"),
        ("PASSED", "first"),
        ("LANG", "C"),
        ("PASSED", "second"),
    ]);
    let lang = Some(OsString::from("en_US.UTF-8"));
    assert_eq!(environment.var_os("LANG"), lang.as_deref());
    let state = State::new(BTreeMap::new(), String::new(), Vec::new());
    assert_eq!(
        environment
            .inherited()
            .command(&state)
            .get(OsStr::new("LANG")),
        lang.as_ref()
    );
    let verified = shell::environment(
        environment.vars(),
        &[],
        &[glob::Pattern::new("PASSED").unwrap()],
    );
    assert_eq!(verified.get(OsStr::new("LANG")), lang.as_ref());
    assert_eq!(verified.get(OsStr::new("PASSED")), Some(&"first".into()));
}

#[test]
fn an_empty_or_unset_path_searches_nothing() {
    assert_eq!(environment(&[("PATH", "")]).path(), Vec::<PathBuf>::new());
    assert_eq!(environment(&[]).path(), Vec::<PathBuf>::new());
    assert_eq!(
        environment(&[("PATH", "/a:/b")]).path(),
        [PathBuf::from("/a"), PathBuf::from("/b")]
    );
}
