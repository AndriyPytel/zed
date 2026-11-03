use crate::items::{Item, ItemKind};

/// Lower is better; `None` means the name does not match the typed prefix at all.
pub fn tier(prefix: &str, name: &str) -> Option<u8> {
    let name = name.trim_start_matches('\'');
    if prefix.is_empty() {
        return Some(1);
    }
    let (p, n) = (prefix.to_lowercase(), name.to_lowercase());
    if p == n {
        Some(0)
    } else if n.starts_with(&p) {
        Some(1)
    } else if camel_hump(&p, name) {
        Some(2)
    } else if n.contains(&p) {
        Some(3)
    } else {
        None
    }
}

fn camel_hump(prefix: &str, name: &str) -> bool {
    let chars: Vec<char> = name.chars().collect();
    let starts: Vec<bool> = chars
        .iter()
        .enumerate()
        .map(|(i, c)| i == 0 || chars[i - 1] == '_' || (c.is_uppercase() && !chars[i - 1].is_uppercase()))
        .collect();
    let want: Vec<char> = prefix.chars().collect();
    fn go(want: &[char], chars: &[char], starts: &[bool], w: usize, c: usize, in_hump: bool) -> bool {
        if w == want.len() {
            return true;
        }
        (c..chars.len()).any(|i| {
            let boundary = starts[i];
            let lower_eq = chars[i].to_lowercase().eq(want[w].to_lowercase());
            if !lower_eq || !(boundary || (in_hump && i == c)) {
                return false;
            }
            go(want, chars, starts, w + 1, i + 1, true)
        })
    }
    go(&want, &chars, &starts, 0, 0, false)
}

fn leading(kind: ItemKind) -> bool {
    !matches!(kind, ItemKind::Keyword | ItemKind::Operator)
}

/// Drops items that do not match, and keywords or operators that match worse than the best field-like item.
pub fn rank(items: Vec<Item>, prefix: &str) -> Vec<Item> {
    let mut scored: Vec<(u8, Item)> = items
        .into_iter()
        .filter_map(|item| tier(prefix, &item.name).map(|t| (t, item)))
        .collect();
    let best = scored.iter().filter(|(_, i)| leading(i.kind)).map(|(t, _)| *t).min();
    scored.retain(|(t, i)| leading(i.kind) || best.is_none_or(|b| *t <= b));
    for (t, item) in &mut scored {
        item.sort = format!("{t}{}", item.sort);
    }
    scored.sort_by(|a, b| a.1.sort.cmp(&b.1.sort));
    scored.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, kind: ItemKind) -> Item {
        Item {
            name: name.into(),
            detail: String::new(),
            insert: name.into(),
            kind,
            sort: format!("{}_{}", if kind == ItemKind::Keyword { 3 } else { 1 }, name.to_lowercase()),
            retrigger: false,
        }
    }

    fn names(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.name.as_str()).collect()
    }

    #[test]
    fn tiers_order_exact_prefix_hump_substring() {
        assert_eq!(tier("name", "Name"), Some(0));
        assert_eq!(tier("na", "Name"), Some(1));
        assert_eq!(tier("cd", "CreatedDate"), Some(2));
        assert_eq!(tier("crd", "CreatedDate"), Some(2));
        assert_eq!(tier("ust", "My_Custom__c"), Some(3));
        assert_eq!(tier("cust", "My_Custom__c"), Some(2));
        assert_eq!(tier("mc", "My_Custom__c"), Some(2));
        assert_eq!(tier("zz", "Name"), None);
        assert_eq!(tier("pro", "'Prospect'"), Some(1));
    }

    #[test]
    fn field_beats_keyword_that_matches_worse() {
        let ranked = rank(vec![item("NULLS FIRST", ItemKind::Keyword), item("Name", ItemKind::Field)], "Name");
        assert_eq!(names(&ranked), vec!["Name"]);
    }

    #[test]
    fn keyword_stays_when_no_field_matches_or_it_ties() {
        let ranked = rank(vec![item("FROM", ItemKind::Keyword), item("Id", ItemKind::Field)], "fr");
        assert_eq!(names(&ranked), vec!["FROM"]);
        let ranked = rank(vec![item("LIMIT", ItemKind::Keyword), item("LimitX__c", ItemKind::Field)], "lim");
        assert_eq!(names(&ranked), vec!["LimitX__c", "LIMIT"]);
    }

    #[test]
    fn exact_match_sorts_first() {
        let ranked = rank(vec![item("Names__c", ItemKind::Field), item("Name", ItemKind::Field)], "name");
        assert_eq!(names(&ranked), vec!["Name", "Names__c"]);
    }
}
