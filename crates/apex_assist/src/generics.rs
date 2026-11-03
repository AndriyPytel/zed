pub const GENERIC_TYPES: &[&str] = &["List", "Set", "Map"];

pub fn snippet_for(name: &str) -> Option<&'static str> {
    GENERIC_TYPES
        .iter()
        .find(|t| t.eq_ignore_ascii_case(name))
        .map(|t| if *t == "Map" { "Map<$1, $2>$0" } else if *t == "Set" { "Set<$1>$0" } else { "List<$1>$0" })
}

pub fn constructor_snippet(name: &str) -> Option<&'static str> {
    GENERIC_TYPES
        .iter()
        .find(|t| t.eq_ignore_ascii_case(name))
        .map(|t| if *t == "Map" { "Map<$1, $2>($3)$0" } else if *t == "Set" { "Set<$1>($2)$0" } else { "List<$1>($2)$0" })
}

/// True when the cursor sits inside the angle brackets of a generic type such as `Map<String, |`.
pub fn in_type_arguments(before: &str) -> bool {
    let chars: Vec<char> = before.chars().collect();
    let mut depth = 0;
    for i in (0..chars.len()).rev() {
        match chars[i] {
            '>' => depth += 1,
            '<' if depth > 0 => depth -= 1,
            '<' => {
                let head: String = chars[..i]
                    .iter()
                    .rev()
                    .skip_while(|c| c.is_whitespace())
                    .take_while(|c| c.is_alphanumeric() || **c == '_' || **c == '.')
                    .collect();
                return head.chars().last().is_some_and(char::is_uppercase);
            }
            ';' | '{' | '}' | '(' | ')' | '=' => return false,
            _ => {}
        }
    }
    false
}

pub const BUILTIN_TYPES: &[&str] = &[
    "String", "Integer", "Long", "Double", "Decimal", "Boolean", "Date", "Datetime", "Time", "Id",
    "Blob", "Object", "SObject", "List", "Set", "Map",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_snippets_place_the_cursor_inside_the_brackets() {
        assert_eq!(snippet_for("List"), Some("List<$1>$0"));
        assert_eq!(snippet_for("Set"), Some("Set<$1>$0"));
        assert_eq!(snippet_for("Map"), Some("Map<$1, $2>$0"));
        assert_eq!(snippet_for("ListView"), None);
    }

    #[test]
    fn type_arguments_are_found_after_open_angle_or_comma() {
        assert!(in_type_arguments("List<"));
        assert!(in_type_arguments("    Map<String, "));
        assert!(in_type_arguments("Map<String, List<"));
        assert!(in_type_arguments("public Set<"));
    }

    #[test]
    fn comparisons_and_closed_generics_are_not_type_arguments() {
        assert!(!in_type_arguments("if (count < "));
        assert!(!in_type_arguments("Map<String, Integer> m = "));
        assert!(!in_type_arguments("Integer a = b < "));
        assert!(!in_type_arguments("List<Account> x; "));
    }
}
