//! Keyed list diff for short lists (projects, approval cards): the index
//! operations that turn `old` into `new`, applied in order.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Edit<T> {
    Insert { index: usize, item: T },
    Remove { index: usize },
    Update { index: usize, item: T },
}

/// Edits turning `old` into `new`. Items are matched by `key`; a matched
/// item that differs becomes an `Update`, a moved one a remove plus insert.
pub(crate) fn keyed_diff<T, K>(old: &[T], new: &[T], key: impl Fn(&T) -> K) -> Vec<Edit<T>>
where
    T: Clone + PartialEq,
    K: PartialEq,
{
    let mut edits = Vec::new();
    let mut current: Vec<T> = old.to_vec();

    // Removals first, from the back so indexes stay valid.
    for index in (0..current.len()).rev() {
        let k = key(&current[index]);
        if !new.iter().any(|item| key(item) == k) {
            current.remove(index);
            edits.push(Edit::Remove { index });
        }
    }

    for (index, item) in new.iter().enumerate() {
        let k = key(item);
        match current.get(index) {
            Some(existing) if key(existing) == k => {
                if existing != item {
                    current[index] = item.clone();
                    edits.push(Edit::Update {
                        index,
                        item: item.clone(),
                    });
                }
            }
            _ => {
                if let Some(from) = current.iter().position(|c| key(c) == k) {
                    current.remove(from);
                    edits.push(Edit::Remove { index: from });
                }
                current.insert(index, item.clone());
                edits.push(Edit::Insert {
                    index,
                    item: item.clone(),
                });
            }
        }
    }
    edits
}

#[cfg(test)]
pub(crate) fn apply<T: Clone>(list: &mut Vec<T>, edits: &[Edit<T>]) {
    for edit in edits {
        match edit {
            Edit::Insert { index, item } => list.insert(*index, item.clone()),
            Edit::Remove { index } => {
                list.remove(*index);
            }
            Edit::Update { index, item } => list[*index] = item.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn applying_the_diff_gives_the_new_list(
            old in prop::collection::vec((0u8..12, 0u8..3), 0..12),
            new in prop::collection::vec((0u8..12, 0u8..3), 0..12),
        ) {
            // Keys are unique within a list, like IDs.
            let dedupe = |list: Vec<(u8, u8)>| {
                let mut seen = Vec::new();
                list.into_iter().filter(|(k, _)| {
                    let fresh = !seen.contains(k);
                    seen.push(*k);
                    fresh
                }).collect::<Vec<_>>()
            };
            let (old, new) = (dedupe(old), dedupe(new));
            let edits = keyed_diff(&old, &new, |(k, _)| *k);
            let mut list = old.clone();
            apply(&mut list, &edits);
            prop_assert_eq!(&list, &new);
            if old == new {
                prop_assert!(edits.is_empty());
            }
        }
    }

    #[test]
    fn a_changed_item_is_one_update() {
        let edits = keyed_diff(&[(1, 'a'), (2, 'b')], &[(1, 'a'), (2, 'c')], |i| i.0);
        assert_eq!(
            edits,
            vec![Edit::Update {
                index: 1,
                item: (2, 'c')
            }]
        );
    }
}
