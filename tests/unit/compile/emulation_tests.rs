use super::*;

fn values(words: &[&str]) -> Vec<Option<String>> {
    words.iter().map(|word| Some((*word).to_string())).collect()
}

#[test]
fn emulate_runs_code_only_as_zsh_takes_its_words() {
    let read = |words: &[&str]| code(&values(words)).map(|code| (code.words, code.text));
    let words = |words: &[&str]| words.iter().map(|word| (*word).to_string()).collect();
    assert_eq!(
        read(&["sh", "-c", "source /etc/profile"]),
        Some((words(&["sh"]), Some("source /etc/profile".to_string())))
    );
    assert_eq!(
        read(&["-R", "ksh", "-o", "globdots", "+o", "unset", "-c", "-c"]),
        Some((
            words(&["-R", "ksh", "-o", "globdots", "+o", "unset"]),
            Some("-c".to_string())
        ))
    );
    let unread = [Some("sh".to_string()), Some("-c".to_string()), None];
    let code = code(&unread).unwrap();
    assert_eq!((code.words, code.text), (words(&["sh"]), None));

    for refused in [
        &["sh"][..],
        &["-c", "true"],
        &["sh", "-c"],
        &["sh", "-c", "true", "more"],
        &["-L", "sh", "-c", "true"],
        &["-LR", "sh", "-c", "true"],
        &["sh", "-y", "-c", "true"],
        &["sh", "-o", "-c", "true"],
        &["-R", "-c", "true"],
        &["", "-c", "true"],
    ] {
        assert!(read(refused).is_none(), "{refused:?}");
    }
    let hidden = [None, Some("-c".to_string()), Some("true".to_string())];
    assert!(super::code(&hidden).is_none());
}

#[test]
fn only_emulate_zsh_with_no_more_than_its_flags_sets_zshs_own_emulation() {
    for words in [
        &["zsh"][..],
        &["-L", "zsh"],
        &["-R", "zsh"],
        &["-LR", "zsh"],
    ] {
        assert!(own(&values(words)), "{words:?}");
    }
    for words in [
        &["sh"][..],
        &["zsh", "-o", "shglob"],
        &["-l", "zsh"],
        &["zsh", "-c", "true"],
        &[],
    ] {
        assert!(!own(&values(words)), "{words:?}");
    }
    assert!(!own(&[None]));
}
