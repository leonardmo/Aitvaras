//! How a windowed list moves from one `seq` range to the next. Shared by
//! the activity log and chat transcripts: rows are numbered from 1 without
//! gaps, so a window is a plain inclusive range.

/// Inclusive `seq` range.
pub(crate) type Range = (u64, u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowPlan {
    /// Send everything again: the ranges don't overlap.
    Reset,
    /// Turn the old rows into the new ones, in this order: drop rows from
    /// the front and back, then add rows before and after.
    Steps {
        trim_front: u64,
        trim_back: u64,
        prepend: Option<Range>,
        append: Option<Range>,
        /// The rows both windows hold (they may have changed in place).
        kept: Option<Range>,
    },
}

impl WindowPlan {
    const NOTHING: WindowPlan = WindowPlan::Steps {
        trim_front: 0,
        trim_back: 0,
        prepend: None,
        append: None,
        kept: None,
    };
}

/// The plan from `old` to `new`. An empty window that fills (a list's first
/// rows) appends, like any other new row.
pub(crate) fn plan(old: Option<Range>, new: Option<Range>) -> WindowPlan {
    match (old, new) {
        (None, None) => WindowPlan::NOTHING,
        (None, Some(range)) => WindowPlan::Steps {
            trim_front: 0,
            trim_back: 0,
            prepend: None,
            append: Some(range),
            kept: None,
        },
        (Some(_), None) => WindowPlan::Reset,
        (Some((old_first, old_last)), Some((first, last))) => {
            if first > old_last || old_first > last {
                return WindowPlan::Reset;
            }
            WindowPlan::Steps {
                trim_front: first.saturating_sub(old_first),
                trim_back: old_last.saturating_sub(last),
                prepend: (first < old_first).then_some((first, old_first - 1)),
                append: (last > old_last).then_some((old_last + 1, last)),
                kept: Some((first.max(old_first), last.min(old_last))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn apply(rows: &mut Vec<u64>, plan: WindowPlan, new: Option<Range>) {
        match plan {
            WindowPlan::Reset => *rows = new.map_or(Vec::new(), |(f, l)| (f..=l).collect()),
            WindowPlan::Steps {
                trim_front,
                trim_back,
                prepend,
                append,
                kept,
            } => {
                rows.drain(..trim_front as usize);
                rows.truncate(rows.len() - trim_back as usize);
                if let Some((first, last)) = kept {
                    assert_eq!(rows.first(), Some(&first));
                    assert_eq!(rows.last(), Some(&last));
                }
                if let Some((f, l)) = prepend {
                    rows.splice(0..0, f..=l);
                }
                if let Some((f, l)) = append {
                    rows.extend(f..=l);
                }
            }
        }
    }

    fn range() -> impl Strategy<Value = Option<Range>> {
        prop::option::of((1u64..40, 0u64..20).prop_map(|(f, n)| (f, f + n)))
    }

    proptest! {
        #[test]
        fn the_plan_turns_the_old_rows_into_the_new(old in range(), new in range()) {
            let mut rows: Vec<u64> = old.map_or(Vec::new(), |(f, l)| (f..=l).collect());
            apply(&mut rows, plan(old, new), new);
            let expected: Vec<u64> = new.map_or(Vec::new(), |(f, l)| (f..=l).collect());
            prop_assert_eq!(rows, expected);
        }
    }
}
