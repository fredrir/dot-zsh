use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

use super::*;
use crate::exec::observe::Question;

const SAMPLE: [&str; 11] = [
    "C",
    "en_US.UTF-8",
    "en_US.utf8",
    "C.utf8",
    "et_EE.UTF-8",
    "lt_LT.UTF-8",
    "nb_NO.UTF-8",
    "cs_CZ.UTF-8",
    "de_DE.ISO8859-1",
    "kk_KZ.PT154",
    "C.UTF-8",
];

// a pattern of text, `*`, `?` and classes as the parts `generated` takes
fn parts(pattern: &str) -> Vec<Vec<Piece>> {
    let part = |part: &str| {
        let mut pieces: Vec<Piece> = Vec::new();
        let mut rest = part;
        while let Some(first) = rest.chars().next() {
            let wild = match first {
                '*' | '?' => 1,
                '[' => rest.find(']').unwrap() + 1,
                _ => 0,
            };
            match (wild, pieces.last_mut()) {
                (0, Some(Piece::Text(text))) => text.push(first),
                (0, _) => pieces.push(Piece::Text(first.to_string())),
                _ => pieces.push(Piece::Wild(rest[..wild].to_string())),
            }
            rest = &rest[wild.max(first.len_utf8())..];
        }
        pieces
    };
    pattern.split('/').map(part).collect()
}

fn zsh() -> PathBuf {
    crate::verify::shell_path(&crate::build::Environment::capture()).unwrap()
}

// the words zsh itself makes of the pattern in a shell started in `locale`
fn truth(pattern: &str, locale: &str) -> Vec<String> {
    let source = source(&parts(pattern));
    let printed = Command::new(zsh())
        .args([
            "-fc",
            &format!("for word in {source}; do print -rN -- $word; done"),
        ])
        .env_clear()
        .env("LC_ALL", locale)
        .output()
        .unwrap();
    let printed = String::from_utf8(printed.stdout).unwrap();
    printed.split_terminator('\0').map(str::to_string).collect()
}

fn installed() -> Vec<String> {
    let listed = Command::new("locale").arg("-a").output();
    let listed = listed.map(|listed| String::from_utf8_lossy(&listed.stdout).into_owned());
    let listed = listed.unwrap_or_default();
    let named = |name: &str| name == "C" || listed.lines().any(|line| line == name);
    let sample = SAMPLE.iter().filter(|name| named(name));
    sample.map(ToString::to_string).collect()
}

fn known(locale: &str) -> Locale {
    Locale {
        collate: locale.to_string(),
        ctype: locale.to_string(),
    }
}

fn tree(names: &[&str]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for name in names {
        match name.strip_suffix('/') {
            Some(dir) => fs::create_dir_all(root.path().join(dir)).unwrap(),
            None => fs::write(root.path().join(name), "").unwrap(),
        }
    }
    root
}

#[test]
fn a_pattern_gives_the_words_zsh_makes_of_it_in_the_shells_locale() {
    let root = tree(&[
        ".zsh_local",
        ".hidden/",
        "a.zsh",
        "b.zsh",
        "10-x.zsh",
        "2-y.zsh",
        "it's [x] *?.zsh",
        "sub/",
        "sub/inner.zsh",
        "empty/",
    ]);
    symlink("sub", root.path().join("link")).unwrap();
    symlink("a.zsh", root.path().join("file-link")).unwrap();
    symlink("nowhere", root.path().join("dangling")).unwrap();
    let base = root.path().display().to_string();
    let patterns = [
        "/.zsh_*",
        "/.*",
        "/*",
        "/*/",
        "//*.zsh",
        "/*.zsh",
        "/[0-9]*",
        "/?.zsh",
        "/[!a-b]*.zsh",
        "/sub/*",
        "/empty/*",
        "/none/*",
        "/*/*",
        "/*/*/",
        "/it's*",
        "/*x]*",
        "/a.zsh",
        "/gone",
        "/*//",
        "/sub/",
        "/l?nk/inner.zsh",
    ];
    for pattern in patterns {
        let pattern = format!("{base}{pattern}");
        for locale in installed() {
            let found = generated(&parts(&pattern), Some(&known(&locale)));
            assert_eq!(
                found,
                Some(truth(&pattern, &locale)),
                "{pattern} in {locale}"
            );
        }
        if let Some(words) = generated(&parts(&pattern), None) {
            let ordered = installed()
                .into_iter()
                .filter(|locale| locale != "kk_KZ.PT154");
            for locale in ordered {
                assert_eq!(words, truth(&pattern, &locale), "{pattern} in {locale}");
            }
        }
    }
    let dotted = format!("{base}/.zsh_local");
    assert_eq!(
        generated(&parts(&format!("{base}/.zsh_*")), None),
        Some(vec![dotted])
    );
    let dirs = generated(&parts(&format!("{base}/*/")), Some(&known("C")));
    let named = ["empty/", "link/", "sub/"].map(|dir| format!("{base}/{dir}"));
    assert_eq!(dirs, Some(named.to_vec()));
    assert_eq!(generated(&parts("relative/*"), None), None);
}

#[test]
fn words_whose_order_is_the_locales_are_left_to_zsh_unless_the_locale_is_known() {
    let root = tree(&[
        "a.zsh",
        "B.zsh",
        "aa.zsh",
        "ab.zsh",
        "sysinfo.zsh",
        "size.zsh",
    ]);
    let pattern = format!("{}/*.zsh", root.path().display());
    let orders: Vec<Vec<String>> = installed()
        .iter()
        .filter(|locale| *locale != "kk_KZ.PT154")
        .map(|locale| truth(&pattern, locale))
        .collect();
    let agreed = orders.windows(2).all(|pair| pair[0] == pair[1]);
    let found = generated(&parts(&pattern), None);
    assert_eq!(found.is_some(), agreed, "{orders:?}");
    for locale in installed() {
        let found = generated(&parts(&pattern), Some(&known(&locale)));
        assert_eq!(found, Some(truth(&pattern, &locale)), "{locale}");
    }
    let one = format!("{}/siz*.zsh", root.path().display());
    assert_eq!(generated(&parts(&one), None), Some(truth(&one, "C")));
}

#[test]
fn a_locale_with_no_order_for_the_words_is_not_counted() {
    let root = tree(&["dir/", "alpha", "broken"]);
    let pattern = format!("{}/*", root.path().display());
    let expected =
        ["alpha", "broken", "dir"].map(|name| format!("{}/{name}", root.path().display()));
    assert_eq!(generated(&parts(&pattern), None), Some(expected.to_vec()));
}

#[test]
fn a_name_that_is_not_plain_text_needs_a_known_locale() {
    let root = tree(&["a.zsh", "\u{e9}.zsh"]);
    let pattern = format!("{}/*.zsh", root.path().display());
    assert_eq!(generated(&parts(&pattern), None), None);
    for locale in installed()
        .iter()
        .filter(|locale| locale.ends_with("UTF-8"))
    {
        let found = generated(&parts(&pattern), Some(&known(locale)));
        assert_eq!(found, Some(truth(&pattern, locale)), "{locale}");
    }
    let other = tree(&["a.zsh"]);
    fs::create_dir(other.path().join("d")).unwrap();
    let plain = format!("{}/*.zsh", other.path().display());
    assert!(generated(&parts(&plain), None).is_some());
}

#[test]
fn each_directory_a_pattern_can_read_is_an_input_the_build_records() {
    let root = tree(&["a.zsh", "note.txt", "sub/", "sub/x.zsh", "other/"]);
    let base = root.path().to_path_buf();
    let nested = format!("{}/*/*.zsh", base.display());
    let (found, trace) = observe::record(|| generated(&parts(&nested), None));
    assert_eq!(found, Some(vec![format!("{}/sub/x.zsh", base.display())]));
    let below = |question: &Question| match question {
        Question::Names(path, _) | Question::Dir(path) => path.starts_with(&base),
        _ => false,
    };
    let seen = trace
        .seen
        .into_iter()
        .filter(|(question, _)| below(question));
    let seen: Vec<(Question, u64)> = seen.collect();
    let asked = |question: &Question| seen.iter().any(|(asked, _)| asked == question);
    assert!(
        asked(&Question::Names(base.join(""), "*".into())),
        "{seen:?}"
    );
    assert!(asked(&Question::Names(base.join("sub/"), "*.zsh".into())));
    assert!(asked(&Question::Names(base.join("other/"), "*.zsh".into())));
    assert!(asked(&Question::Dir(base.join("sub"))) && asked(&Question::Dir(base.join("a.zsh"))));
    let changed = || observe::changed(&seen, |_| None).cloned();
    assert_eq!(changed(), None);
    fs::write(base.join("sub/note.txt"), "").unwrap();
    assert_eq!(changed(), None);
    fs::write(base.join("other/y.zsh"), "").unwrap();
    assert_eq!(
        changed(),
        Some(Question::Names(base.join("other/"), "*.zsh".into()))
    );
    fs::remove_file(base.join("other/y.zsh")).unwrap();
    fs::remove_dir(base.join("other")).unwrap();
    fs::write(base.join("other"), "").unwrap();
    assert_eq!(changed(), Some(Question::Dir(base.join("other"))));

    let tail = format!("{}/*/x.zsh", base.display());
    let ((), trace) = observe::record(|| drop(generated(&parts(&tail), None)));
    let present = Question::Present(base.join("sub/x.zsh"));
    assert!(trace.seen.contains_key(&present), "{:?}", trace.seen);
}

#[test]
fn an_answer_is_kept_until_what_was_listed_changes() {
    let root = tree(&["1.zsh", "2.zsh"]);
    let kept = tempfile::tempdir().unwrap();
    let file = kept.path().join(cache::FILE);
    let pattern = format!("{}/*.zsh", root.path().display());
    let words = |names: &[&str]| -> Option<Vec<String>> {
        let named = names
            .iter()
            .map(|name| format!("{}/{name}", root.path().display()));
        Some(named.collect())
    };
    let ask = || {
        let environment = crate::build::Environment::capture();
        let cache = Cache::load(file.clone());
        let env = environment.inherited().zsh();
        let _asked = asking(&zsh(), env, &environment.path(), &cache);
        let found = generated(&parts(&pattern), None);
        cache.save().unwrap();
        found
    };
    assert_eq!(ask(), words(&["1.zsh", "2.zsh"]));
    let stored = fs::read_to_string(&file).unwrap();
    assert!(
        stored.contains("\"filenames\"") && stored.contains("\"locale\""),
        "{stored}"
    );
    let other_way = stored
        .replace("/1.zsh", "/0.zsh")
        .replace("/2.zsh", "/1.zsh")
        .replace("/0.zsh", "/2.zsh");
    assert_ne!(other_way, stored);
    fs::write(&file, other_way).unwrap();
    assert_eq!(ask(), words(&["2.zsh", "1.zsh"]));
    fs::write(root.path().join("3.zsh"), "").unwrap();
    assert_eq!(ask(), words(&["1.zsh", "2.zsh", "3.zsh"]));
}

#[test]
fn an_answer_that_names_what_no_listing_holds_is_not_taken() {
    let root = tree(&["a.zsh", "sub/", "sub/b.zsh"]);
    let base = root.path().display().to_string();
    let pattern = parts(&format!("{base}/*/*.zsh"));
    let listed = Listed::of(&pattern).unwrap();
    let holds = |word: &str| listed.holds(&pattern, &[format!("{base}{word}")]);
    assert!(holds("/sub/b.zsh"));
    assert!(!holds("/sub/c.zsh"));
    assert!(!holds("/a.zsh/b.zsh"));
    assert!(!holds("/sub/b.zsh/"));
    assert!(!holds("/b.zsh"));
    assert!(!listed.holds(&pattern, &["/elsewhere/sub/b.zsh".to_string()]));
}

#[test]
fn nothing_is_asked_where_the_build_did_not_say_whom_to_ask() {
    let root = tree(&["a.zsh"]);
    let pattern = parts(&format!("{}/*.zsh", root.path().display()));
    let asked = std::thread::spawn(move || ASKING.with_borrow(Option::is_some));
    assert!(!asked.join().unwrap());
    let cache = Cache::default();
    let environment = crate::build::Environment::capture();
    {
        let _asked = asking(&zsh(), Vars::new(), &environment.path(), &cache);
        assert!(ASKING.with_borrow(Option::is_some));
        assert!(generated(&pattern, None).is_some());
    }
    assert!(!ASKING.with_borrow(Option::is_some));
}

#[test]
fn a_name_that_is_not_text_stops_no_build_and_leaves_the_pattern_to_zsh() {
    use std::os::unix::ffi::OsStrExt;
    let root = tree(&["a.zsh"]);
    let odd = std::ffi::OsStr::from_bytes(b"b\xff.zsh");
    if fs::write(root.path().join(odd), "").is_err() {
        return;
    }
    let pattern = format!("{}/*.zsh", root.path().display());
    assert_eq!(generated(&parts(&pattern), None), None);
    assert_eq!(generated(&parts(&pattern), Some(&known("C"))), None);
    let other = format!("{}/a*.zsh", root.path().display());
    assert_eq!(generated(&parts(&other), None), Some(truth(&other, "C")));
}
