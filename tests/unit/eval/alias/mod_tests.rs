use super::*;

// `merge` name by name, with no table sharing its map: a name the sides set
// otherwise, or one of them not at all, has any text either gave it
fn merged_one_by_one(
    left: &BTreeMap<String, Entry>,
    right: &BTreeMap<String, Entry>,
) -> BTreeMap<String, Entry> {
    let texts = |entry: Option<&Entry>| match entry {
        Some(Entry::Known { text, .. }) => Some(vec![text.clone()]),
        Some(Entry::Unknown { texts, .. }) => texts.clone().map(Vec::from_iter),
        None => Some(Vec::new()),
    };
    let mut left = left.clone();
    let names: BTreeSet<String> = left.keys().chain(right.keys()).cloned().collect();
    for name in names {
        let (one, other) = (left.get(&name), right.get(&name));
        if one == other {
            continue;
        }
        let global = match (one.map(Entry::global), other.map(Entry::global)) {
            (None, Some(global)) | (Some(global), None) => global,
            (Some(one), Some(other)) if one == other => one,
            _ => None,
        };
        let texts = match (texts(one), texts(other)) {
            (Some(one), Some(other)) => Some(one.into_iter().chain(other).collect()),
            _ => None,
        };
        left.insert(name, Entry::Unknown { global, texts });
    }
    left
}

fn changed(table: &Table, steps: &[usize]) -> Table {
    let mut table = table.clone();
    for step in steps {
        let name = ["ll", "la", "gs", "zsh"][step % 4];
        let kind = [Kind::Regular, Kind::Global, Kind::Suffix][step / 4 % 3];
        match step / 12 % 6 {
            0 => table.define(kind, name, Some(format!("text {}", step % 2))),
            1 => table.define(kind, name, None),
            2 => table.remove(kind == Kind::Suffix, name),
            3 => table.maybe_remove(kind == Kind::Suffix, name),
            4 => table.forget(name),
            _ => table.remove_where(kind == Kind::Suffix, |candidate| candidate < name),
        }
    }
    table
}

#[test]
fn merging_leaves_what_merging_name_by_name_left() {
    let steps = |seed: usize, count: usize| -> Vec<usize> {
        (0..count)
            .map(|at| (seed * 31 + at * 17 + seed / 7) % 72)
            .collect()
    };
    for seed in 0..2000 {
        let base = changed(&Table::default(), &steps(seed, seed % 5));
        let left = changed(&base, &steps(seed + 1, seed % 4));
        let right = changed(&base, &steps(seed + 2, seed / 4 % 4));
        let mut merged = left.clone();
        merged.merge(&right);
        assert_eq!(
            *merged.names,
            merged_one_by_one(&left.names, &right.names),
            "seed {seed}"
        );
        assert_eq!(
            *merged.suffixes,
            merged_one_by_one(&left.suffixes, &right.suffixes),
            "seed {seed}"
        );
    }
}

#[test]
fn a_change_between_two_tables_is_applied_to_a_third() {
    let before = changed(&Table::default(), &[0, 5, 14]);
    let mut after = before.clone();
    after.define(Kind::Regular, "ll", Some("ls -l".into()));
    after.remove(false, "la");
    let mut target = changed(&Table::default(), &[1, 2]);
    let untouched = target.clone();
    target.apply(&before, &before);
    assert!(target.names.same(&untouched.names));
    target.apply(&before, &after);
    assert_eq!(target.names.get("ll"), after.names.get("ll"));
    assert!(!target.names.contains_key("la") && target.names.contains_key("gs"));
    assert!(target.suffixes.same(&untouched.suffixes));
}

#[test]
fn a_clone_shares_what_neither_table_has_written_since() {
    let first = changed(&Table::default(), &[0, 5, 14]);
    let mut second = first.clone();
    second.remove(false, "absent");
    second.define(Kind::Regular, "ll", Some("text 0".into()));
    second.merge(&first);
    assert!(second.names.same(&first.names) && second.suffixes.same(&first.suffixes));
    second.define(Kind::Regular, "ll", Some("other".into()));
    assert!(!second.names.same(&first.names) && second.suffixes.same(&first.suffixes));
    assert_eq!(
        first.names.get("ll"),
        changed(&Table::default(), &[0]).names.get("ll")
    );
}

#[test]
fn definitions_are_the_table_written_out_whichever_was_written_last() {
    let steps = |seed: usize, count: usize| -> Vec<usize> {
        (0..count)
            .map(|at| (seed * 31 + at * 17 + seed / 7) % 72)
            .collect()
    };
    let mut tables = vec![Table::default()];
    for seed in 0..600 {
        let from = &tables[seed * 7 % tables.len()];
        let table = changed(from, &steps(seed, seed % 3));
        let marker = ["MARK", "OTHER"][seed / 5 % 2];
        assert_eq!(table.definitions(marker), table.written(marker), "{seed}");
        assert_eq!(table.definitions(marker), table.written(marker), "{seed}");
        tables.push(table);
        tables.truncate(8 + seed % 5);
    }

    let mut table = Table::default();
    table.define(Kind::Regular, "ll", Some("ls -l".into()));
    table.define(Kind::Global, "G", None);
    table.define(Kind::Suffix, "txt", Some("less".into()));
    let text = "alias -g -- 'G=MARK'\nalias -- 'll=ls -l'\nalias -s -- 'txt=less'\n";
    assert_eq!(table.definitions("MARK"), text);
    let shares = table.clone();
    table.define(Kind::Regular, "ll", Some("ls -la".into()));
    assert_eq!(shares.definitions("MARK"), text);
    assert_eq!(shares.definitions("OTHER"), text.replace("MARK", "OTHER"));
    assert_eq!(table.definitions("MARK"), text.replace("ls -l", "ls -la"));
    table.option = Some(false);
    let off = format!("{}setopt no_aliases\n", text.replace("ls -l", "ls -la"));
    assert_eq!(table.parse_definitions("MARK"), off);
    assert_eq!(shares.parse_definitions("MARK"), text);
}

#[test]
fn an_alias_that_names_a_returning_alias_on_one_path_may_return() {
    let mut inner = Table::default();
    inner.define(Kind::Regular, "inner", Some("return".into()));
    let mut left = inner.clone();
    left.define(Kind::Regular, "maybe", Some("inner".into()));
    assert!(left.may_return("maybe"));

    let mut right = inner.clone();
    right.define(Kind::Regular, "maybe", Some("true".into()));
    let mut merged = left.clone();
    merged.merge(&right);
    assert!(merged.may_return("maybe"), "{merged:?}");

    let mut removed = left.clone();
    removed.maybe_remove(false, "maybe");
    assert!(removed.may_return("maybe"), "{removed:?}");
}

#[test]
fn an_alias_names_in_turn_the_aliases_its_texts_may_name() {
    let mut table = Table::default();
    table.define(Kind::Regular, "ll", Some("ls -l".to_string()));
    table.define(Kind::Regular, "ls", Some("ls --color".to_string()));
    table.define(Kind::Regular, "lt", Some("ll -t".to_string()));
    table.define(Kind::Regular, "run", None);
    let named = |table: &Table, word: &str| table.named_in_turn(word);
    assert_eq!(named(&table, "lt"), Some(vec!["ll".into(), "ls".into()]));
    assert_eq!(named(&table, "other"), Some(Vec::new()));
    assert_eq!(named(&table, "run"), None);
    let mut one_path = table.clone();
    one_path.remove(false, "lt");
    one_path.merge(&table);
    assert_eq!(named(&one_path, "lt"), Some(vec!["ll".into(), "ls".into()]));
    table.maybe_remove(false, "lt");
    assert_eq!(named(&table, "lt"), Some(vec!["ll".into(), "ls".into()]));
    table.forget("ll");
    assert_eq!(named(&table, "lt"), None);
}
