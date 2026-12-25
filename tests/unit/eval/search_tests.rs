use super::*;

fn dirs(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(PathBuf::from).collect()
}

fn array(words: &[&str]) -> Var {
    Var::Array(words.iter().map(ToString::to_string).collect())
}

// the search path after `path=(before... $path after...)`
fn around(search: &Search, before: &[&str], after: &[&str]) -> Search {
    let Var::Array(marks) = search.marked("path") else {
        panic!("path is an array");
    };
    let words = before.iter().map(ToString::to_string);
    let words = words
        .chain(marks)
        .chain(after.iter().map(ToString::to_string));
    search.assigned(&Var::Array(words.collect())).unwrap()
}

// the file the first directory among `holding` gives for a command
#[allow(clippy::option_option)]
fn found(search: &Search, holding: &[&str]) -> Option<Option<PathBuf>> {
    search.first(
        |dir| match holding.iter().any(|held| Path::new(held) == dir) {
            true => Held::Answer(dir.join("tool")),
            false => Held::Nothing,
        },
    )
}

#[test]
fn what_a_shell_starts_with_is_followed_for_commands_and_not_known_as_a_value() {
    let search = Search::started(dirs(&["/own/bin", "/usr/bin"]));
    assert_eq!(search.value("path"), Var::Unknown);
    assert_eq!(search.value("PATH"), Var::Unknown);
    assert_eq!(search.followed(), Some("/own/bin:/usr/bin".into()));
    assert_eq!(
        found(&search, &["/usr/bin"]),
        Some(Some("/usr/bin/tool".into()))
    );
    assert_eq!(found(&search, &[]), Some(None));
}

#[test]
fn a_path_assigned_whole_is_known_as_a_value() {
    let search = Search::whole(&Var::Scalar("/a:/b".into())).unwrap();
    assert_eq!(search.value("path"), array(&["/a", "/b"]));
    assert_eq!(search.value("PATH"), Var::Scalar("/a:/b".into()));
    assert_eq!(
        Search::whole(&Var::Scalar(String::new()))
            .unwrap()
            .value("path"),
        array(&[])
    );
    assert!(Search::whole(&Var::Unknown).is_none() && Search::whole(&Var::Unset).is_none());
}

#[test]
fn directories_placed_around_the_old_path_are_searched_in_their_place() {
    let start = Search::started(dirs(&["/usr/bin"]));
    let search = around(&start, &["/front"], &["/back"]);
    assert_eq!(search.value("path"), Var::Unknown);
    assert_eq!(search.followed(), Some("/front:/usr/bin:/back".into()));
    assert_eq!(
        found(&search, &["/back", "/usr/bin"]),
        Some(Some("/usr/bin/tool".into()))
    );
    let Var::Scalar(marks) = search.marked("PATH") else {
        panic!("PATH is a scalar");
    };
    let again = search
        .assigned(&Var::Scalar(format!("/first:{marks}")))
        .unwrap();
    assert_eq!(
        again.followed(),
        Some("/first:/front:/usr/bin:/back".into())
    );
    assert!(
        search
            .assigned(&Var::Scalar(format!("/x{marks}")))
            .is_none()
    );
    assert!(search.assigned(&array(&["\u{2}9\u{2}"])).is_none());
}

#[test]
fn a_directory_only_one_path_adds_decides_a_command_it_does_not_hold() {
    let start = Search::started(dirs(&["/usr/bin", "/opt/sbin"]));
    let added = around(&start, &["/added"], &[]);
    let joined = added.join(&start).unwrap();
    assert_eq!(joined, start.join(&added).unwrap());
    assert_eq!(joined.value("path"), Var::Unknown);
    assert_eq!(joined.followed(), None);
    assert_eq!(
        found(&joined, &["/usr/bin"]),
        Some(Some("/usr/bin/tool".into()))
    );
    assert_eq!(found(&joined, &["/added", "/usr/bin"]), None);
    assert_eq!(found(&joined, &["/added"]), None);
    assert_eq!(found(&joined, &[]), Some(None));
    let listed = around(&start, &["/opt/sbin"], &[]).join(&start).unwrap();
    assert_eq!(
        found(&listed, &["/opt/sbin"]),
        Some(Some("/opt/sbin/tool".into()))
    );
}

#[test]
fn paths_that_agree_on_nothing_keep_every_place_as_one_only_some_have() {
    let whole = Search::whole(&array(&["/a", "/b"])).unwrap();
    let start = Search::started(dirs(&["/usr/bin"]));
    let joined = whole.join(&start).unwrap();
    assert_eq!(found(&joined, &["/a"]), None);
    assert_eq!(found(&joined, &["/usr/bin"]), None);
    assert_eq!(found(&joined, &[]), Some(None));
    let other = Search::started(dirs(&["/bin"]));
    assert!(start.join(&other).is_none());
}

#[test]
fn more_places_only_some_paths_add_than_the_build_follows_leave_nothing_known() {
    let start = Search::started(dirs(&["/usr/bin"]));
    let mut search = start.clone();
    for index in 0..MAYBE {
        search = around(&search, &[&format!("/added/{index}")], &[])
            .join(&search)
            .unwrap();
    }
    assert_eq!(
        found(&search, &["/usr/bin"]),
        Some(Some("/usr/bin/tool".into()))
    );
    assert!(around(&search, &["/one/more"], &[]).join(&search).is_none());
}

#[test]
fn a_directory_put_in_front_is_listed_once() {
    let mut search = Search::whole(&array(&["/a", "/b"])).unwrap();
    search.prepend(&dirs(&["/b", "/c"]));
    assert_eq!(search.value("path"), array(&["/b", "/c", "/a"]));
    let mut start = Search::started(dirs(&["/usr/bin"]));
    start.prepend(&dirs(&["/usr/bin"]));
    assert_eq!(start.followed(), Some("/usr/bin".into()));
}

#[test]
fn the_places_ahead_of_what_a_shell_starts_with_end_where_it_starts() {
    let start = Search::started(dirs(&["/usr/bin"]));
    let search = around(&start, &["/front"], &["/back"]);
    let ahead = search.ahead();
    assert_eq!(found(&ahead, &["/front"]), Some(Some("/front/tool".into())));
    assert_eq!(found(&ahead, &["/usr/bin", "/back"]), Some(None));
    let whole = Search::whole(&array(&["/a", "/b"])).unwrap();
    assert_eq!(found(&whole.ahead(), &["/b"]), Some(Some("/b/tool".into())));
}
