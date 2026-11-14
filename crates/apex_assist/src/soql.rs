use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Word,
    Str,
    Num,
    Op,
    Punct,
}

#[derive(Clone, Debug)]
pub struct Tok {
    pub kind: Kind,
    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clause {
    Select,
    From,
    Where,
    Having,
    GroupBy,
    OrderBy,
    Limit,
    Offset,
    With,
    For,
    Using,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Position {
    Statement,
    SelectList,
    Fields { filterable: bool },
    Objects,
    Keywords(Vec<&'static str>),
    Operators { field: Vec<String> },
    Values { field: Vec<String> },
    Bind,
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    pub position: Position,
    pub object: Option<String>,
    pub outer_object: Option<String>,
    pub path: Vec<String>,
    pub prefix: Range<usize>,
}

const AFTER_FROM: &[&str] = &[
    "WHERE", "WITH", "USING SCOPE", "GROUP BY", "ORDER BY", "LIMIT", "OFFSET", "FOR",
];
const AFTER_WHERE: &[&str] = &[
    "AND", "OR", "WITH", "GROUP BY", "ORDER BY", "LIMIT", "OFFSET", "FOR",
];
const SCOPES: &[&str] = &[
    "Everything", "Mine", "Mine_and_My_Groups", "My_Territory", "My_Team_Territory", "Team", "Delegated",
];
const AFTER_GROUP: &[&str] = &["HAVING", "ORDER BY", "LIMIT", "OFFSET"];
const AFTER_ORDER: &[&str] = &["LIMIT", "OFFSET"];
pub fn lex(text: &str) -> Vec<Tok> {
    let mut tokens = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = text[i..].chars().next().unwrap();
        let start = i;
        if c.is_whitespace() {
            i += c.len_utf8();
        } else if text[i..].starts_with("//") {
            i = text[i..].find('\n').map_or(text.len(), |n| i + n);
        } else if text[i..].starts_with("/*") {
            i = text[i + 2..].find("*/").map_or(text.len(), |n| i + 2 + n + 2);
        } else if c == '\'' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'\'' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(text.len());
            tokens.push(Tok { kind: Kind::Str, range: start..i });
        } else if c.is_alphanumeric() || c == '_' {
            while let Some(n) = text[i..].chars().next().filter(|n| n.is_alphanumeric() || *n == '_') {
                i += n.len_utf8();
            }
            let kind = if c.is_ascii_digit() { Kind::Num } else { Kind::Word };
            tokens.push(Tok { kind, range: start..i });
        } else if "=<>!".contains(c) {
            while i < bytes.len() && "=<>!".contains(bytes[i] as char) {
                i += 1;
            }
            tokens.push(Tok { kind: Kind::Op, range: start..i });
        } else {
            i += c.len_utf8();
            tokens.push(Tok { kind: Kind::Punct, range: start..i });
        }
    }
    tokens
}

struct Query<'a> {
    text: &'a str,
    tokens: &'a [Tok],
}

impl Query<'_> {
    fn is_word(&self, index: usize, word: &str) -> bool {
        self.tokens
            .get(index)
            .is_some_and(|t| t.kind == Kind::Word && self.text[t.range.clone()].eq_ignore_ascii_case(word))
    }

    fn is_punct(&self, index: usize, punct: char) -> bool {
        self.tokens
            .get(index)
            .is_some_and(|t| t.kind == Kind::Punct && self.text[t.range.clone()].starts_with(punct))
    }

    fn word(&self, index: usize) -> Option<&str> {
        self.tokens
            .get(index)
            .filter(|t| t.kind == Kind::Word)
            .map(|t| &self.text[t.range.clone()])
    }

    fn is_select(&self, index: usize) -> bool {
        self.is_word(index, "SELECT")
    }

    fn opens(&self, index: usize) -> bool {
        ["(", "[", "{"].iter().any(|p| self.is_punct(index, p.chars().next().unwrap()))
    }

    fn closes(&self, index: usize) -> bool {
        [')', ']', '}'].iter().any(|p| self.is_punct(index, *p))
    }

    fn end_of_group(&self, from: usize, stop_at_semicolon: bool) -> usize {
        let mut depth = 0i32;
        for index in from..self.tokens.len() {
            if self.opens(index) {
                depth += 1;
            } else if self.closes(index) {
                depth -= 1;
                if depth < 0 {
                    return index;
                }
            } else if stop_at_semicolon && depth == 0 && self.is_punct(index, ';') {
                return index;
            }
        }
        self.tokens.len()
    }

    fn top_level(&self, from: usize, to: usize) -> Vec<usize> {
        let mut depth = 0i32;
        let mut out = Vec::new();
        for index in from..to {
            if self.opens(index) {
                if depth == 0 {
                    out.push(index);
                }
                depth += 1;
            } else if self.closes(index) {
                depth -= 1;
                if depth == 0 {
                    out.push(index);
                }
            } else if depth == 0 {
                out.push(index);
            }
        }
        out
    }

    fn clause_of(&self, index: usize) -> Option<(Clause, usize)> {
        let by = |c| if self.is_word(index + 1, "BY") { (c, index + 1) } else { (c, index) };
        let word = self.word(index)?.to_ascii_uppercase();
        Some(match word.as_str() {
            "SELECT" => (Clause::Select, index),
            "FROM" => (Clause::From, index),
            "WHERE" => (Clause::Where, index),
            "HAVING" => (Clause::Having, index),
            "GROUP" => by(Clause::GroupBy),
            "ORDER" => by(Clause::OrderBy),
            "LIMIT" => (Clause::Limit, index),
            "OFFSET" => (Clause::Offset, index),
            "WITH" => (Clause::With, index),
            "FOR" => (Clause::For, index),
            "USING" => (Clause::Using, index),
            _ => return None,
        })
    }

    fn from_object(&self, select: usize, end: usize) -> Option<String> {
        let top = self.top_level(select, end);
        let from = top.iter().copied().find(|&i| self.is_word(i, "FROM"))?;
        top.iter()
            .copied()
            .find(|&i| i > from)
            .and_then(|i| self.word(i))
            .map(str::to_string)
    }

    fn path_before(&self, mut index: usize) -> (Vec<String>, usize) {
        let mut path = Vec::new();
        while index >= 2 && self.is_punct(index - 1, '.') {
            match self.word(index - 2) {
                Some(word) => path.push(word.to_string()),
                None => break,
            }
            index -= 2;
        }
        path.reverse();
        (path, index)
    }

    fn field_ending_at(&self, last: usize) -> Vec<String> {
        let Some(word) = self.word(last) else {
            return Vec::new();
        };
        let (mut path, _) = self.path_before(last);
        path.push(word.to_string());
        path
    }
}

fn keywords(list: &[&'static str], prefix_list: &[&'static str]) -> Position {
    let mut all = prefix_list.to_vec();
    all.extend_from_slice(list);
    Position::Keywords(all)
}

pub fn analyze(text: &str, offset: usize, whole_document: bool) -> Option<Context> {
    let tokens = lex(text);
    let query = Query { text, tokens: &tokens };
    let current = tokens
        .iter()
        .position(|t| t.kind == Kind::Word && t.range.start < offset && offset <= t.range.end);
    let prefix = match current {
        Some(i) => tokens[i].range.start..offset,
        None => offset..offset,
    };
    let boundary = current.unwrap_or_else(|| tokens.iter().take_while(|t| t.range.end <= offset).count());
    if tokens.iter().any(|t| {
        t.kind == Kind::Str && t.range.start < offset && (offset < t.range.end || !text[t.range.clone()].ends_with('\''))
    }) {
        return None;
    }

    let mut stack: Vec<usize> = Vec::new();
    for index in 0..boundary {
        if query.opens(index) {
            stack.push(index);
        } else if query.closes(index) {
            stack.pop();
        }
    }

    let region_select = if whole_document {
        let select = (0..tokens.len()).find(|&i| query.is_select(i)).filter(|&i| i < boundary);
        let Some(select) = select else {
            return (boundary == 0).then(|| Context {
                position: Position::Statement,
                object: None,
                outer_object: None,
                path: Vec::new(),
                prefix,
            });
        };
        select
    } else {
        let bracket = stack
            .iter()
            .rev()
            .copied()
            .find(|&i| query.is_punct(i, '[') && query.is_select(i + 1))?;
        bracket + 1
    };
    let in_region: Vec<usize> = stack.iter().copied().filter(|&i| i >= region_select).collect();
    let subqueries: Vec<usize> = in_region
        .iter()
        .copied()
        .filter(|&i| query.is_punct(i, '(') && query.is_select(i + 1))
        .map(|i| i + 1)
        .collect();
    let scope = subqueries.last().copied().unwrap_or(region_select);
    let scope_end = if subqueries.is_empty() {
        query.end_of_group(scope, true)
    } else {
        query.end_of_group(scope, false)
    };
    let parent_scope = if subqueries.len() >= 2 {
        subqueries[subqueries.len() - 2]
    } else {
        region_select
    };
    let object = query.from_object(scope, scope_end);
    let outer_object = if scope != region_select {
        let parent_end = query.end_of_group(parent_scope, parent_scope == region_select);
        query.from_object(parent_scope, parent_end)
    } else {
        None
    };

    let inner_paren = in_region.iter().copied().rfind(|&i| i > scope && query.is_punct(i, '('));
    let top = query.top_level(scope, boundary);
    let clause_limit = inner_paren.unwrap_or(boundary);
    let (clause, clause_end) = top
        .iter()
        .copied()
        .filter(|&i| i < clause_limit)
        .filter_map(|i| query.clause_of(i))
        .last()?;

    let (path_words, path_start) = {
        let (path, first) = query.path_before(boundary);
        if path.is_empty() && boundary > 0 && query.is_punct(boundary - 1, '.') {
            return None;
        }
        (path, first)
    };
    let qualified = !path_words.is_empty();

    let seq_from = inner_paren.map_or(clause_end + 1, |p| p + 1);
    let seq: Vec<usize> = query
        .top_level(seq_from.min(path_start), path_start)
        .into_iter()
        .filter(|&i| i > clause_end || inner_paren.is_some())
        .collect();
    let paren_prev = inner_paren.and_then(|p| p.checked_sub(1));
    let last = seq.last().copied();
    let before_last = seq.len().checked_sub(2).map(|n| seq[n]);

    let bind = last.is_some_and(|l| query.is_punct(l, ':'))
        && !before_last.is_some_and(|b| {
            query.word(b).is_some_and(|w| {
                !["IN", "LIKE", "INCLUDES", "EXCLUDES", "AND", "OR", "NOT"]
                    .iter()
                    .any(|k| w.eq_ignore_ascii_case(k))
            })
        });
    let make = |position| Context {
        position,
        object: object.clone(),
        outer_object: outer_object.clone(),
        path: path_words.clone(),
        prefix: prefix.clone(),
    };
    if last.is_some_and(|l| query.is_punct(l, ':')) {
        return Some(make(if bind { Position::Bind } else { Position::Nothing }));
    }
    let is_comma = |i: usize| query.is_punct(i, ',');

    let position = match clause {
        Clause::Select => {
            if qualified || last.is_none_or(is_comma) {
                if qualified { Position::Fields { filterable: false } } else { Position::SelectList }
            } else if inner_paren.is_some() {
                Position::Nothing
            } else {
                Position::Keywords(vec!["FROM"])
            }
        }
        Clause::From => match last {
            None if inner_paren.is_none() => Position::Objects,
            _ if qualified => Position::Nothing,
            Some(_) if inner_paren.is_none() => Position::Keywords(AFTER_FROM.to_vec()),
            _ => Position::Nothing,
        },
        Clause::Where | Clause::Having => {
            let operator_word = |i: usize| {
                query
                    .word(i)
                    .is_some_and(|w| ["LIKE", "IN", "INCLUDES", "EXCLUDES"].iter().any(|k| w.eq_ignore_ascii_case(k)))
            };
            let is_operator = |i: usize| operator_word(i) || tokens.get(i).is_some_and(|t| t.kind == Kind::Op);
            let join_word = |i: usize| {
                query
                    .word(i)
                    .is_some_and(|w| ["AND", "OR", "NOT"].iter().any(|k| w.eq_ignore_ascii_case(k)))
            };
            let field_before = |op: usize| {
                let mut field_end = op.saturating_sub(1);
                if query.is_word(field_end, "NOT") {
                    field_end = field_end.saturating_sub(1);
                }
                query.field_ending_at(field_end)
            };
            match (inner_paren, last) {
                (Some(_), None) => match paren_prev {
                    Some(p) if operator_word(p) => Position::Values { field: field_before(p) },
                    Some(p) if query.word(p).is_some() && !join_word(p) => Position::Nothing,
                    _ => Position::Fields { filterable: true },
                },
                (_, None) => Position::Fields { filterable: true },
                (_, Some(_)) if qualified => Position::Fields { filterable: true },
                (_, Some(l)) if join_word(l) => Position::Fields { filterable: true },
                (_, Some(l)) if is_operator(l) => Position::Values { field: field_before(l) },
                (Some(_), Some(l)) if is_comma(l) => {
                    let mut p = paren_prev;
                    while let Some(i) = p {
                        if operator_word(i) {
                            break;
                        }
                        p = i.checked_sub(1);
                    }
                    Position::Values { field: p.map(field_before).unwrap_or_default() }
                }
                (Some(_), Some(_)) => Position::Nothing,
                (None, Some(l)) => {
                    let value_complete = query.word(l).is_none()
                        || before_last.is_some_and(is_operator)
                        || before_last.is_some_and(|b| query.is_punct(b, ':'));
                    if value_complete {
                        if clause == Clause::Having {
                            keywords(AFTER_GROUP, &["AND", "OR"])
                        } else {
                            Position::Keywords(AFTER_WHERE.to_vec())
                        }
                    } else {
                        Position::Operators { field: query.field_ending_at(l) }
                    }
                }
            }
        }
        Clause::GroupBy | Clause::OrderBy => {
            let group = clause == Clause::GroupBy;
            match last {
                _ if qualified => Position::Fields { filterable: false },
                None => Position::Fields { filterable: false },
                Some(l) if is_comma(l) => Position::Fields { filterable: false },
                Some(_) if inner_paren.is_some() => Position::Nothing,
                Some(_) if group => Position::Keywords(AFTER_GROUP.to_vec()),
                Some(l) if query.is_word(l, "NULLS") => Position::Keywords(vec!["FIRST", "LAST"]),
                Some(l) if query.is_word(l, "ASC") || query.is_word(l, "DESC") => {
                    keywords(AFTER_ORDER, &["NULLS FIRST", "NULLS LAST"])
                }
                Some(l) if query.is_word(l, "FIRST") || query.is_word(l, "LAST") => Position::Keywords(AFTER_ORDER.to_vec()),
                Some(_) => keywords(AFTER_ORDER, &["ASC", "DESC", "NULLS FIRST", "NULLS LAST"]),
            }
        }
        Clause::Limit => match last {
            Some(_) if inner_paren.is_none() => Position::Keywords(vec!["OFFSET", "FOR"]),
            _ => Position::Nothing,
        },
        Clause::Offset => match last {
            Some(_) if inner_paren.is_none() => Position::Keywords(vec!["FOR"]),
            _ => Position::Nothing,
        },
        Clause::With => match last {
            None => Position::Keywords(vec!["SECURITY_ENFORCED", "USER_MODE", "SYSTEM_MODE", "DATA CATEGORY"]),
            Some(_) => Position::Keywords(AFTER_GROUP[1..].iter().copied().chain(["GROUP BY"]).collect()),
        },
        Clause::For => match last {
            None => Position::Keywords(vec!["UPDATE", "VIEW", "REFERENCE"]),
            Some(_) => Position::Nothing,
        },
        Clause::Using => match last {
            None => Position::Keywords(vec!["SCOPE"]),
            Some(l) if query.is_word(l, "SCOPE") => Position::Keywords(SCOPES.to_vec()),
            Some(_) => Position::Nothing,
        },
    };
    Some(make(position))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(query: &str) -> Option<Context> {
        let offset = query.find('|').unwrap();
        let text = query.replacen('|', "", 1);
        analyze(&text, offset, false)
    }

    fn at_file(query: &str) -> Option<Context> {
        let offset = query.find('|').unwrap();
        let text = query.replacen('|', "", 1);
        analyze(&text, offset, true)
    }

    fn position(query: &str) -> Position {
        at(query).unwrap().position
    }

    #[test]
    fn outside_soql_is_not_a_context() {
        assert!(at("Integer x = foo(|);").is_none());
        assert!(at("List<Account> a = [SELECT Id FROM Account]; Str|").is_none());
        assert!(at("String s = 'SELECT |';").is_none());
    }

    #[test]
    fn select_list_knows_the_from_object_after_the_cursor() {
        let context = at("List<Account> a = [SELECT Id, Na| FROM Account WHERE Name = 'x'];").unwrap();
        assert_eq!(context.position, Position::SelectList);
        assert_eq!(context.object.as_deref(), Some("Account"));
        assert_eq!(context.prefix, 30..32);
    }

    #[test]
    fn select_list_starts_right_after_select() {
        assert_eq!(position("x = [SELECT | FROM Contact];"), Position::SelectList);
        assert_eq!(position("x = [SELECT Id,| FROM Contact];"), Position::SelectList);
    }

    #[test]
    fn from_follows_a_finished_select_list() {
        assert_eq!(position("x = [SELECT Id, Name |"), Position::Keywords(vec!["FROM"]));
        assert_eq!(position("x = [SELECT Id, Name FRO|"), Position::Keywords(vec!["FROM"]));
    }

    #[test]
    fn from_offers_objects_and_then_clause_keywords() {
        assert_eq!(position("x = [SELECT Id FROM |];"), Position::Objects);
        assert_eq!(position("x = [SELECT Id FROM Acc|];"), Position::Objects);
        assert_eq!(position("x = [SELECT Id FROM Account |];"), Position::Keywords(AFTER_FROM.to_vec()));
    }

    #[test]
    fn where_clause_walks_field_operator_value() {
        let where_fields = Position::Fields { filterable: true };
        assert_eq!(position("x = [SELECT Id FROM Account WHERE |];"), where_fields);
        assert_eq!(position("x = [SELECT Id FROM Account WHERE Na|];"), where_fields);
        assert_eq!(
            position("x = [SELECT Id FROM Account WHERE Name |];"),
            Position::Operators { field: vec!["Name".into()] }
        );
        assert_eq!(
            position("x = [SELECT Id FROM Account WHERE Owner.Name |];"),
            Position::Operators { field: vec!["Owner".into(), "Name".into()] }
        );
        assert_eq!(
            position("x = [SELECT Id FROM Account WHERE Type = |];"),
            Position::Values { field: vec!["Type".into()] }
        );
        assert_eq!(
            position("x = [SELECT Id FROM Account WHERE Type IN (|];"),
            Position::Values { field: vec!["Type".into()] }
        );
        assert_eq!(
            position("x = [SELECT Id FROM Account WHERE Type IN ('a', |];"),
            Position::Values { field: vec!["Type".into()] }
        );
        assert_eq!(
            position("x = [SELECT Id FROM Account WHERE Name = 'a' |];"),
            Position::Keywords(AFTER_WHERE.to_vec())
        );
        assert_eq!(position("x = [SELECT Id FROM Account WHERE Name = 'a' AND |];"), where_fields);
        assert_eq!(position("x = [SELECT Id FROM Account WHERE (Name = 'a' OR |)];"), where_fields);
        assert_eq!(position("x = [SELECT Id FROM Account WHERE NOT |];"), where_fields);
    }

    #[test]
    fn bind_variable_is_recognised_but_date_literals_are_not() {
        assert_eq!(position("x = [SELECT Id FROM Account WHERE Id IN :|];"), Position::Bind);
        assert_eq!(position("x = [SELECT Id FROM Account WHERE Name = :na|];"), Position::Bind);
        assert_eq!(position("x = [SELECT Id FROM Account WHERE CreatedDate > LAST_N_DAYS:|];"), Position::Nothing);
    }

    #[test]
    fn relationship_path_sets_the_qualifier() {
        let context = at("x = [SELECT Id, Owner.Na| FROM Account];").unwrap();
        assert_eq!(context.path, vec!["Owner"]);
        assert_eq!(context.position, Position::Fields { filterable: false });
        let context = at("x = [SELECT Owner.Manager.| FROM Account];").unwrap();
        assert_eq!(context.path, vec!["Owner", "Manager"]);
        let context = at("x = [SELECT Id FROM Account WHERE Owner.|];").unwrap();
        assert_eq!(context.path, vec!["Owner"]);
    }

    #[test]
    fn order_group_limit_keywords() {
        assert_eq!(position("x = [SELECT Id FROM Account ORDER BY |];"), Position::Fields { filterable: false });
        assert_eq!(
            position("x = [SELECT Id FROM Account ORDER BY Name |];"),
            Position::Keywords(vec!["ASC", "DESC", "NULLS FIRST", "NULLS LAST", "LIMIT", "OFFSET"])
        );
        assert_eq!(
            position("x = [SELECT Id FROM Account ORDER BY Name DESC |];"),
            Position::Keywords(vec!["NULLS FIRST", "NULLS LAST", "LIMIT", "OFFSET"])
        );
        assert_eq!(position("x = [SELECT Id FROM Account GROUP BY |];"), Position::Fields { filterable: false });
        assert_eq!(
            position("x = [SELECT Id FROM Account GROUP BY Name |];"),
            Position::Keywords(AFTER_GROUP.to_vec())
        );
        assert_eq!(position("x = [SELECT Id FROM Account LIMIT 5 |];"), Position::Keywords(vec!["OFFSET", "FOR"]));
        assert_eq!(position("x = [SELECT Id FROM Account LIMIT |];"), Position::Nothing);
    }

    #[test]
    fn with_for_and_using_have_their_own_keywords() {
        assert_eq!(
            position("x = [SELECT Id FROM Account WITH |];"),
            Position::Keywords(vec!["SECURITY_ENFORCED", "USER_MODE", "SYSTEM_MODE", "DATA CATEGORY"])
        );
        assert_eq!(
            position("x = [SELECT Id FROM Account LIMIT 1 FOR |];"),
            Position::Keywords(vec!["UPDATE", "VIEW", "REFERENCE"])
        );
        assert_eq!(position("x = [SELECT Id FROM Account USING |];"), Position::Keywords(vec!["SCOPE"]));
        assert_eq!(position("x = [SELECT Id FROM Account USING SCOPE |];"), Position::Keywords(SCOPES.to_vec()));
    }

    #[test]
    fn subquery_has_its_own_object_and_clause() {
        let context = at("x = [SELECT Id, (SELECT Id, | FROM Contacts) FROM Account];").unwrap();
        assert_eq!(context.position, Position::SelectList);
        assert_eq!(context.object.as_deref(), Some("Contacts"));
        assert_eq!(context.outer_object.as_deref(), Some("Account"));
        let context = at("x = [SELECT Id, (SELECT Id FROM |) FROM Account];").unwrap();
        assert_eq!(context.position, Position::Objects);
        assert_eq!(context.outer_object.as_deref(), Some("Account"));
        let context = at("x = [SELECT Id, (SELECT Id FROM Contacts) FROM |];").unwrap();
        assert_eq!(context.position, Position::Objects);
        assert_eq!(context.outer_object, None);
    }

    #[test]
    fn function_call_in_select_list_offers_fields() {
        let context = at("x = [SELECT COUNT(|) FROM Account];").unwrap();
        assert_eq!(context.position, Position::SelectList);
        assert_eq!(context.object.as_deref(), Some("Account"));
    }

    #[test]
    fn unclosed_query_stops_at_semicolon() {
        let context = at("x = [SELECT Id, | \nFROM Account WHERE Name = 'a';\nInteger y = 1;").unwrap();
        assert_eq!(context.object.as_deref(), Some("Account"));
        assert!(at("x = [SELECT Id FROM Account];\nInteger y = |").is_none());
    }

    #[test]
    fn soql_file_starts_with_a_statement_keyword() {
        let context = at_file("|").unwrap();
        assert_eq!(context.position, Position::Statement);
        assert_eq!(context.prefix, 0..0);
        let context = at_file("SEL|").unwrap();
        assert_eq!(context.position, Position::Statement);
        assert_eq!(context.prefix, 0..3);
        assert_eq!(at_file("\n  |").unwrap().position, Position::Statement);
    }

    #[test]
    fn soql_file_after_another_statement_or_in_a_string_is_not_a_context() {
        assert!(at_file("FIND {Acme} RETURNING |").is_none());
        assert!(at_file("FIND |").is_none());
        assert!(at_file("SELECT Id FROM Account WHERE Name = 'Ac|").is_none());
        assert!(at("SEL|").is_none());
    }

    #[test]
    fn select_list_without_from_has_no_object() {
        let context = at_file("SELECT Id, |").unwrap();
        assert_eq!(context.position, Position::SelectList);
        assert_eq!(context.object, None);
        let context = at_file("SELECT Id, Na| FROM Account").unwrap();
        assert_eq!(context.object.as_deref(), Some("Account"));
    }

    #[test]
    fn soql_file_is_one_query() {
        let context = at_file("SELECT Id, | FROM Contact").unwrap();
        assert_eq!(context.position, Position::SelectList);
        assert_eq!(context.object.as_deref(), Some("Contact"));
    }

    #[test]
    fn strings_and_comments_hide_brackets() {
        assert!(at("String s = '[SELECT '; Integer |").is_none());
        let context = at("x = [SELECT Id /* ] */ , | FROM Account];").unwrap();
        assert_eq!(context.object.as_deref(), Some("Account"));
    }
}
