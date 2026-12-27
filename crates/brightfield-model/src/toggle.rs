//! What a click does to a set of chosen values, for a mark that toggles and for
//! a legend of names.

/// The values chosen after a click, or `None` when the click clears them.
///
/// `hit` is the value clicked, or `None` for a click on empty space. `adding` is
/// whether Shift or Command was held, which adds the value or takes it away and
/// leaves the rest. Without it a click chooses that value alone, and a click on
/// the only chosen value clears it.
#[must_use]
pub fn after_click<T: Clone + PartialEq>(
    chosen: &[T],
    hit: Option<&T>,
    adding: bool,
) -> Option<Vec<T>> {
    let hit = hit?;
    if adding && !chosen.is_empty() {
        let mut next: Vec<T> = chosen.iter().filter(|v| *v != hit).cloned().collect();
        if next.len() == chosen.len() {
            next.push(hit.clone());
        }
        return (!next.is_empty()).then_some(next);
    }
    match chosen {
        [only] if only == hit => None,
        _ => Some(vec![hit.clone()]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_click_chooses_one_value_and_a_second_click_on_it_clears() {
        assert_eq!(after_click(&[], Some(&"a"), false), Some(vec!["a"]));
        assert_eq!(after_click(&["a"], Some(&"b"), false), Some(vec!["b"]));
        assert_eq!(after_click(&["a"], Some(&"a"), false), None);
        // One of several is not the only one, so it is kept alone.
        assert_eq!(after_click(&["a", "b"], Some(&"a"), false), Some(vec!["a"]));
    }

    #[test]
    fn an_adding_click_adds_and_takes_away() {
        assert_eq!(after_click(&["a"], Some(&"b"), true), Some(vec!["a", "b"]));
        assert_eq!(after_click(&["a", "b"], Some(&"a"), true), Some(vec!["b"]));
        assert_eq!(after_click(&["a"], Some(&"a"), true), None);
        assert_eq!(after_click(&[], Some(&"a"), true), Some(vec!["a"]));
    }

    #[test]
    fn a_click_on_empty_space_clears_whether_or_not_it_adds() {
        assert_eq!(after_click(&["a", "b"], None, false), None);
        assert_eq!(after_click(&["a", "b"], None, true), None);
    }
}
