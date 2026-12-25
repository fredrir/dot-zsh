use std::time::{Duration, SystemTime};

use super::*;

fn executable(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn header(magic: [u8; 4], version: &str) -> Vec<u8> {
    let mut bytes = magic.to_vec();
    bytes.extend([1, 0x24, 0xa0, 0x0a]);
    bytes.extend(version.as_bytes());
    bytes.extend([0; 12]);
    bytes
}

fn touch(path: &Path, time: SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

#[test]
fn the_version_is_read_from_either_byte_order() {
    let dir = tempfile::tempdir().unwrap();
    let wordcode = dir.path().join("a.zwc");
    for magic in [[7, 6, 5, 4], [4, 5, 6, 7]] {
        fs::write(&wordcode, header(magic, "5.9")).unwrap();
        assert_eq!(version(&wordcode).as_deref(), Some("5.9"));
    }
    fs::write(&wordcode, header([0, 0, 0, 0], "5.9")).unwrap();
    assert_eq!(version(&wordcode), None);
    fs::write(&wordcode, [7, 6, 5, 4, 1]).unwrap();
    assert_eq!(version(&wordcode), None);
}

#[test]
fn compiled_wordcode_ends_up_newer_than_its_source() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("a.zsh");
    fs::write(&source, "print a\n").unwrap();
    touch(&source, SystemTime::now() + Duration::from_secs(60));
    let zsh = dir.path().join("zsh");
    executable(
        &zsh,
        "#!/bin/sh\nprintf wordcode > \"$4\"\nchmod 444 \"$4\"\ntouch -t 200001010000 \"$4\"\n\
         basename \"$4\" > \"$4.name\"\nmv \"$4.name\" \"${4%/*}/staged\"\n",
    );
    compile(&zsh, &source, &Vars::new()).unwrap();
    let wordcode = path(&source);
    assert_eq!(fs::read_to_string(&wordcode).unwrap(), "wordcode");
    let staged = fs::read_to_string(dir.path().join("staged")).unwrap();
    assert!(
        staged.starts_with(".a.zsh.zwc.") && staged.ends_with(".zwc\n"),
        "{staged}"
    );
    fs::remove_file(dir.path().join("staged")).unwrap();
    assert!(modified(&wordcode).unwrap() > modified(&source).unwrap());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);

    executable(&zsh, "#!/bin/sh\necho 'no luck' >&2\nexit 1\n");
    let error = compile(&zsh, &source, &Vars::new())
        .unwrap_err()
        .to_string();
    assert!(error.ends_with(": no luck"), "{error}");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn wordcode_is_current_when_newer_and_from_the_same_version() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("a.zsh");
    let wordcode = path(&source);
    assert_eq!(wordcode, dir.path().join("a.zsh.zwc"));
    fs::write(&source, "print a\n").unwrap();
    assert!(!current(&source, &wordcode, "5.9"));

    fs::write(&wordcode, header([7, 6, 5, 4], "5.9")).unwrap();
    let now = SystemTime::now();
    touch(&source, now);
    touch(&wordcode, now + Duration::from_millis(1));
    assert!(current(&source, &wordcode, "5.9"));
    assert!(!current(&source, &wordcode, "5.9.1"));

    touch(&wordcode, now);
    assert!(!current(&source, &wordcode, "5.9"));
}

fn zsh() -> PathBuf {
    crate::verify::shell_path(&crate::build::Environment::capture()).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

// what zsh makes of `source` where it is
fn in_place(source: &Path) -> Vec<u8> {
    let made = source.with_extension("made.zwc");
    let ran = std::process::Command::new(zsh())
        .args(["-fc", "zcompile -U -- $1 $2", "zsh"])
        .arg(&made)
        .arg(source)
        .status()
        .unwrap();
    assert!(ran.success());
    let bytes = fs::read(&made).unwrap();
    fs::remove_file(made).unwrap();
    bytes
}

// zsh pads the strings at the end of each half of a wordcode file with bytes it
// never set, so two runs of it on one text may differ there and nowhere else
fn settled(mut bytes: Vec<u8>) -> Vec<u8> {
    let half = bytes.len() / 2;
    for end in [half, bytes.len()] {
        for byte in &mut bytes[end.saturating_sub(3)..end] {
            *byte = 0;
        }
    }
    bytes
}

#[test]
fn wordcode_made_aside_is_what_zsh_makes_of_the_bundle_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("out/bundle.zsh");
    let text = "greet() { print hello }\nalias later='print -r -- bundle.zsh'\n";
    let staged = stage(&zsh(), &source, text, &Vars::new()).unwrap().unwrap();
    assert!(!source.exists() && !path(&source).exists());
    let aside = names(&dir.path().join("out"));
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert!(
        aside[0].starts_with('.') && aside[0].len() == "bundle.zsh.zwc".len(),
        "{aside:?}"
    );

    fs::write(&source, text).unwrap();
    staged.install(&source).unwrap();
    assert_eq!(
        names(&dir.path().join("out")),
        ["bundle.zsh", "bundle.zsh.zwc"]
    );
    assert_eq!(
        settled(fs::read(path(&source)).unwrap()),
        settled(in_place(&source))
    );
    let ran = std::process::Command::new(zsh())
        .args(["-fc", "source \"$1\"; greet", "zsh"])
        .arg(&source)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "hello\n");
    let modified = |path: &Path| fs::metadata(path).unwrap().modified().unwrap();
    assert!(modified(&path(&source)) > modified(&source));
    assert!(modified(&path(&source)) <= SystemTime::now());
}

#[test]
fn text_zsh_cannot_parse_is_refused_before_anything_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("bundle.zsh");
    fs::write(&source, "kept=1\n").unwrap();
    fs::write(path(&source), "wordcode").unwrap();

    let text = "one=1\n  cat <<EOF >/dev/null && {\n  two=2\n}\n";
    let Err(refused) = stage(&zsh(), &source, text, &Vars::new()) else {
        panic!("staged {text}");
    };
    let told = refused.to_string();
    assert!(
        matches!(refused, Error::BundleUnparsed { written: false, .. }),
        "{told}"
    );
    assert_eq!(
        told,
        format!(
            "{}:5: zsh cannot parse the bundle near `\\n': ; not written, the bundle there is as it was",
            source.display()
        )
    );
    let Err(refused) = stage(&zsh(), &source, "a=1\n  x=1 &\n", &Vars::new()) else {
        panic!("staged");
    };
    let told = refused.to_string();
    assert!(
        told.contains(":2: zsh cannot parse the bundle near `&': x=1 &; not written"),
        "{told}"
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), "kept=1\n");
    assert_eq!(fs::read_to_string(path(&source)).unwrap(), "wordcode");
    assert_eq!(names(dir.path()), ["bundle.zsh", "bundle.zsh.zwc"]);

    fs::write(&source, "a=1\nx=1 &\n").unwrap();
    let here = compile(&zsh(), &source, &Vars::new()).unwrap_err();
    let told = here.to_string();
    assert!(
        matches!(here, Error::BundleUnparsed { written: true, .. }),
        "{told}"
    );
    assert!(
        told.ends_with(":2: zsh cannot parse the bundle near `&': x=1 &"),
        "{told}"
    );
}

#[test]
fn a_bundle_is_compiled_in_place_when_no_wordcode_could_be_made_aside() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("bundle.zsh");
    let silent = dir.path().join("zsh");
    executable(&silent, "#!/bin/sh\nexit 4\n");
    assert!(
        stage(&silent, &source, "new=1\n", &Vars::new())
            .unwrap()
            .is_none()
    );
    assert_eq!(names(dir.path()), ["zsh"]);

    let short = dir.path().join("a.sh");
    assert!(
        stage(&zsh(), &short, "new=1\n", &Vars::new())
            .unwrap()
            .is_none()
    );
    let spaced = dir.path().join("my bundle.zsh");
    assert!(
        stage(&zsh(), &spaced, "new=1\n", &Vars::new())
            .unwrap()
            .is_none()
    );
    let locked = dir.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o500)).unwrap();
    let staged = stage(&zsh(), &locked.join("bundle.zsh"), "new=1\n", &Vars::new());
    fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    assert!(staged.unwrap().is_none());
    assert_eq!(names(dir.path()), ["locked", "zsh"]);
}
