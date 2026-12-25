use std::collections::BTreeSet;

use super::*;

#[test]
fn a_clone_is_one_value_until_either_writes() {
    let first: Shared<BTreeSet<u8>> = [1, 2].into_iter().collect();
    let mut second = first.clone();
    assert!(second.same(&first));
    assert!(second.contains(&1));
    second.insert(3);
    assert!(!second.same(&first));
    assert_eq!(*first, BTreeSet::from([1, 2]));
    assert_eq!(*second, BTreeSet::from([1, 2, 3]));
}

#[test]
fn equal_values_are_equal_whether_or_not_they_are_one() {
    let first = Shared::new(vec![1, 2]);
    let apart = Shared::from(vec![1, 2]);
    assert!(!first.same(&apart));
    assert_eq!(first, apart);
    assert_ne!(first, Shared::new(vec![1]));
    assert_eq!(first, first.clone());
}

#[test]
fn it_prints_and_walks_as_the_value_it_holds() {
    let shared = Shared::new(vec![1, 2]);
    assert_eq!(format!("{shared:?}"), "[1, 2]");
    assert_eq!((&shared).into_iter().sum::<i32>(), 3);
}
