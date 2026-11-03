use crate::soql::{Kind, Tok, lex};
use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Member,
    Annotation,
    New,
    TypesOnly,
    Members,
    Statement,
    Expression,
    Keywords,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    pub place: Place,
    pub keywords: Vec<&'static str>,
    pub prefix: Range<usize>,
}

pub const MODIFIERS: &[&str] = &[
    "public", "private", "protected", "global", "static", "final", "abstract", "virtual", "override",
    "transient", "webservice", "testMethod",
];
const MEMBER_EXTRAS: &[&str] = &["class", "interface", "enum", "void"];
const SHARING: &[&str] = &["with sharing", "without sharing", "inherited sharing"];
const STATEMENTS: &[&str] = &[
    "if", "for", "while", "do", "try", "return", "throw", "break", "continue", "switch on", "insert",
    "update", "delete", "upsert", "undelete", "merge", "final", "new", "this", "super",
];
const EXPRESSION: &[&str] = &["new", "null", "true", "false", "this", "super"];
const SOSL_TAIL: &[&str] = &[
    "IN ALL FIELDS", "IN NAME FIELDS", "IN EMAIL FIELDS", "IN PHONE FIELDS", "IN SIDEBAR FIELDS",
    "RETURNING", "WITH", "LIMIT",
];
const EXPRESSION_PUNCT: &str = "(,?:+-*/&|%!^";

#[derive(Clone, Copy, PartialEq)]
enum Header {
    If,
    Try,
    Else,
    Control,
    Type,
    Method,
    Property,
    Value,
    Block,
}

pub fn inside_literal(text: &str, offset: usize) -> bool {
    let bytes = text.as_bytes();
    let find = |from: usize, needle: &[u8]| {
        (from..bytes.len()).find(|&n| bytes[n..].starts_with(needle)).map_or(bytes.len(), |n| n + needle.len())
    };
    let mut i = 0;
    while i < offset.min(bytes.len()) {
        if bytes[i..].starts_with(b"//") {
            let end = (i..bytes.len()).find(|&n| bytes[n] == b'\n').unwrap_or(bytes.len());
            if offset <= end {
                return true;
            }
            i = end;
        } else if bytes[i..].starts_with(b"/*") {
            let end = find(i + 2, b"*/");
            if offset < end {
                return true;
            }
            i = end;
        } else if bytes[i] == b'\'' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != b'\'' && bytes[j] != b'\n' {
                j += if bytes[j] == b'\\' { 2 } else { 1 };
            }
            if offset <= j {
                return true;
            }
            i = j + 1;
        } else {
            i += 1;
        }
    }
    false
}

struct Tokens<'a> {
    text: &'a str,
    all: &'a [Tok],
}

impl Tokens<'_> {
    fn word(&self, i: usize) -> Option<&str> {
        self.all.get(i).filter(|t| t.kind == Kind::Word).map(|t| &self.text[t.range.clone()])
    }

    fn is_word(&self, i: usize, w: &str) -> bool {
        self.word(i).is_some_and(|x| x.eq_ignore_ascii_case(w))
    }

    fn punct(&self, i: usize) -> Option<char> {
        self.all.get(i).filter(|t| t.kind == Kind::Punct).and_then(|t| self.text[t.range.clone()].chars().next())
    }

    fn is_op(&self, i: usize) -> bool {
        self.all.get(i).is_some_and(|t| t.kind == Kind::Op)
    }

    fn header(&self, open: usize) -> Header {
        let mut start = open;
        let mut depth = 0i32;
        while start > 0 {
            let p = start - 1;
            match self.punct(p) {
                Some(')' | ']') => depth += 1,
                Some('(' | '[') => depth -= 1,
                Some(';' | '{' | '}') if depth <= 0 => break,
                _ => {}
            }
            start = p;
        }
        let words: Vec<String> = (start..open).filter_map(|i| self.word(i)).map(str::to_ascii_lowercase).collect();
        let has = |w: &str| words.iter().any(|x| x == w);
        let has_parens = (start..open).any(|i| self.punct(i) == Some('('));
        match () {
            _ if has("class") || has("interface") || has("enum") => Header::Type,
            _ if has("new") => Header::Value,
            _ if (start..open).any(|i| self.is_op(i)) && !has_parens => Header::Value,
            _ if has("if") => Header::If,
            _ if words.first().is_some_and(|w| w == "else") => Header::Else,
            _ if has("try") => Header::Try,
            _ if has("catch") || has("finally") => Header::Try,
            _ if has("for") || has("while") || has("do") || has("switch") || has("when") => Header::Control,
            _ if has_parens => Header::Method,
            _ if words.is_empty() => Header::Block,
            _ => Header::Property,
        }
    }
}

fn words(list: &[&'static str]) -> Vec<&'static str> {
    list.to_vec()
}

pub fn analyze(text: &str, offset: usize) -> Option<Context> {
    if inside_literal(text, offset) {
        return None;
    }
    let all = lex(text);
    let current = all.iter().position(|t| t.kind == Kind::Word && t.range.start < offset && offset <= t.range.end);
    let prefix = current.map_or(offset..offset, |i| all[i].range.start..offset);
    let boundary = all.iter().take_while(|t| t.range.end <= prefix.start).count();
    let t = Tokens { text, all: &all };
    let make = |place, keywords: Vec<&'static str>| Some(Context { place, keywords, prefix: prefix.clone() });

    let mut open: Vec<usize> = Vec::new();
    let mut pairs: HashMap<usize, usize> = HashMap::new();
    for i in 0..boundary {
        match t.punct(i) {
            Some('(' | '[' | '{') => open.push(i),
            Some(')' | ']' | '}') => {
                if let Some(o) = open.pop() {
                    pairs.insert(i, o);
                }
            }
            _ => {}
        }
    }
    let prev = boundary.checked_sub(1);
    let prev_punct = prev.and_then(|p| t.punct(p));
    let prev_word = prev.and_then(|p| t.word(p)).map(str::to_ascii_lowercase);

    if prev_punct == Some('.') {
        return make(Place::Member, Vec::new());
    }
    if prev_punct == Some('@') {
        return make(Place::Annotation, Vec::new());
    }
    if prev_word.as_deref() == Some("new") {
        return make(Place::New, Vec::new());
    }
    if prev_word.as_deref() == Some("instanceof") {
        return make(Place::TypesOnly, Vec::new());
    }
    if let Some(&bracket) = open.last().filter(|&&o| t.punct(o) == Some('[')) {
        if prev == Some(bracket) {
            let before = bracket.checked_sub(1);
            let opens_query = match before {
                None => true,
                Some(b) => {
                    t.is_op(b)
                        || t.punct(b).is_some_and(|c| "=(,{;?:+-".contains(c))
                        || t.word(b).is_some_and(|w| w.eq_ignore_ascii_case("return"))
                }
            };
            return if opens_query { make(Place::Keywords, words(&["SELECT", "FIND"])) } else { None };
        }
        if t.is_word(bracket + 1, "FIND") {
            let after_term = prev.is_some_and(|p| p > bracket + 1 && (all[p].kind == Kind::Str || t.word(p).is_some()));
            return if after_term { make(Place::Keywords, words(SOSL_TAIL)) } else { None };
        }
        return None;
    }

    let last_is_expression_start = prev_punct.is_some_and(|c| EXPRESSION_PUNCT.contains(c))
        || prev.is_some_and(|p| t.is_op(p) && !matches!(&text[all[p].range.clone()], "<" | ">"))
        || matches!(prev_word.as_deref(), Some("return" | "throw"));
    if last_is_expression_start {
        let keywords = if prev_word.as_deref() == Some("throw") { vec!["new"] } else { words(EXPRESSION) };
        return make(Place::Expression, keywords);
    }
    if open.last().is_some_and(|&o| t.punct(o) != Some('{')) {
        return None;
    }

    let body = match open.last() {
        None => Header::Type,
        Some(&o) => t.header(o),
    };
    let closes_block = |p: usize| pairs.get(&p).copied();
    let statement_start = match prev {
        None => true,
        Some(p) => match t.punct(p) {
            Some(';' | '{' | '}') => true,
            Some(')') => closes_block(p).and_then(|o| o.checked_sub(1)).is_some_and(|b| {
                t.word(b).is_some_and(|w| ["if", "for", "while", "catch", "switch"].iter().any(|k| w.eq_ignore_ascii_case(k)))
            }),
            _ => matches!(prev_word.as_deref(), Some("else" | "do" | "try" | "finally")),
        },
    };

    match body {
        Header::Value => make(Place::Expression, words(EXPRESSION)),
        Header::Type | Header::Property => {
            let annotation_end = prev_punct == Some(')')
                && prev
                    .and_then(closes_block)
                    .and_then(|o| o.checked_sub(2))
                    .is_some_and(|a| t.punct(a) == Some('@'));
            let after_modifier = prev_word.as_deref().is_some_and(|w| {
                MODIFIERS.iter().any(|m| m.eq_ignore_ascii_case(w))
                    || prev.and_then(|p| p.checked_sub(1)).is_some_and(|b| t.punct(b) == Some('@'))
            });
            if let (Some(w), Some(p)) = (prev_word.as_deref(), prev) {
                match w {
                    "extends" | "implements" => return make(Place::TypesOnly, Vec::new()),
                    "with" | "without" | "inherited" => return make(Place::Keywords, vec!["sharing"]),
                    _ => {}
                }
                if let Some(head) = p.checked_sub(1).and_then(|b| t.word(b)) {
                    if head.eq_ignore_ascii_case("class") {
                        return make(Place::Keywords, words(&["extends", "implements"]));
                    }
                    if head.eq_ignore_ascii_case("interface") {
                        return make(Place::Keywords, words(&["extends"]));
                    }
                }
                if p >= 3 && t.is_word(p - 1, "extends") && t.is_word(p - 3, "class") {
                    return make(Place::Keywords, words(&["implements"]));
                }
            }
            if !(statement_start && prev_punct != Some(')') || annotation_end || after_modifier) {
                return None;
            }
            let mut keywords = words(MODIFIERS);
            if body == Header::Property {
                keywords.splice(0..0, ["get", "set"]);
            } else {
                keywords.extend_from_slice(MEMBER_EXTRAS);
                if open.is_empty() {
                    keywords.extend_from_slice(SHARING);
                }
            }
            make(Place::Members, keywords)
        }
        Header::Method | Header::If | Header::Else | Header::Try | Header::Control | Header::Block => {
            if !statement_start {
                return None;
            }
            let mut keywords = words(STATEMENTS);
            if prev_punct == Some('}') {
                let header = prev.and_then(closes_block).map(|o| t.header(o));
                match header {
                    Some(Header::If) => keywords.push("else"),
                    Some(Header::Try) => keywords.extend(["catch", "finally"]),
                    _ => {}
                }
            }
            make(Place::Statement, keywords)
        }
    }
}

pub fn is_terminal(word: &str) -> bool {
    matches!(word, "break" | "continue" | "true" | "false" | "null" | "this" | "super")
}

pub fn opens_parenthesis(word: &str) -> bool {
    matches!(word, "if" | "for" | "while" | "catch")
}

pub const ANNOTATIONS: &[(&str, &str)] = &[
    ("AuraEnabled", "AuraEnabled"),
    ("AuraEnabled(cacheable=true)", "AuraEnabled(cacheable=${1:true})"),
    ("IsTest", "IsTest"),
    ("IsTest(SeeAllData=true)", "IsTest(SeeAllData=${1:true})"),
    ("TestSetup", "TestSetup"),
    ("TestVisible", "TestVisible"),
    ("InvocableMethod", "InvocableMethod(label='${1}' description='${2}' category='${3}')"),
    ("InvocableVariable", "InvocableVariable(label='${1}' description='${2}' required=${3:false})"),
    ("Future", "Future"),
    ("Future(callout=true)", "Future(callout=${1:true})"),
    ("RemoteAction", "RemoteAction"),
    ("ReadOnly", "ReadOnly"),
    ("Deprecated", "Deprecated"),
    ("SuppressWarnings", "SuppressWarnings('${1}')"),
    ("HttpGet", "HttpGet"),
    ("HttpPost", "HttpPost"),
    ("HttpPut", "HttpPut"),
    ("HttpPatch", "HttpPatch"),
    ("HttpDelete", "HttpDelete"),
    ("RestResource", "RestResource(urlMapping='/${1}/*')"),
    ("NamespaceAccessible", "NamespaceAccessible"),
    ("JsonAccess", "JsonAccess(serializable='${1:always}' deserializable='${2:always}')"),
    ("Wire", "Wire"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn at(fixture: &str) -> Option<Context> {
        let offset = fixture.find('|').unwrap();
        analyze(&fixture.replacen('|', "", 1), offset)
    }

    fn keywords(fixture: &str) -> Vec<&'static str> {
        at(fixture).unwrap().keywords
    }

    fn place(fixture: &str) -> Option<Place> {
        at(fixture).map(|c| c.place)
    }

    #[test]
    fn member_access_and_annotations() {
        assert_eq!(place("void f() { acc.|"), Some(Place::Member));
        assert_eq!(place("void f() { acc.na|"), Some(Place::Member));
        assert_eq!(place("@|"), Some(Place::Annotation));
        assert_eq!(place("public class A { @Aur| }"), Some(Place::Annotation));
    }

    #[test]
    fn new_and_instanceof_want_types() {
        assert_eq!(place("void f() { Object o = new |"), Some(Place::New));
        assert_eq!(place("void f() { Object o = new Ac|"), Some(Place::New));
        assert_eq!(place("void f() { if (o instanceof |"), Some(Place::TypesOnly));
    }

    #[test]
    fn bracket_offers_select_and_find() {
        assert_eq!(keywords("void f() { x = [|"), vec!["SELECT", "FIND"]);
        assert_eq!(keywords("void f() { return [SEL|"), vec!["SELECT", "FIND"]);
        assert!(at("void f() { x = arr[|").is_none());
    }

    #[test]
    fn sosl_tail_after_the_search_term() {
        assert!(keywords("void f() { x = [FIND 'abc' |").contains(&"RETURNING"));
        assert!(at("void f() { x = [FIND |").is_none());
    }

    #[test]
    fn statement_start_inside_a_method() {
        let k = keywords("public class A { void f() { | } }");
        assert!(k.contains(&"if") && k.contains(&"return") && k.contains(&"try"));
        assert!(!k.contains(&"public") && !k.contains(&"else"));
        assert_eq!(place("class A { void f() { Integer a = 1; re| } }"), Some(Place::Statement));
        assert_eq!(place("class A { void f() { if (a) | } }"), Some(Place::Statement));
        assert_eq!(place("class A { void f() { else | } }"), Some(Place::Statement));
    }

    #[test]
    fn else_catch_finally_follow_their_blocks() {
        assert!(keywords("class A { void f() { if (a) { b(); } | } }").contains(&"else"));
        assert!(keywords("class A { void f() { try { b(); } | } }").contains(&"catch"));
        assert!(keywords("class A { void f() { try { b(); } catch (Exception e) { } | } }").contains(&"finally"));
        assert!(!keywords("class A { void f() { for (;;) { } | } }").contains(&"else"));
    }

    #[test]
    fn expression_keywords_after_operators() {
        assert_eq!(place("class A { void f() { Integer a = | } }"), Some(Place::Expression));
        assert_eq!(place("class A { void f() { foo(1, | } }"), Some(Place::Expression));
        assert_eq!(place("class A { void f() { return | } }"), Some(Place::Expression));
        assert_eq!(keywords("class A { void f() { throw | } }"), vec!["new"]);
        assert_eq!(place("class A { Integer a = | }"), Some(Place::Expression));
    }

    #[test]
    fn class_body_offers_modifiers_and_declarations() {
        let k = keywords("public class A { | }");
        assert!(k.contains(&"static") && k.contains(&"void") && k.contains(&"class"));
        assert!(!k.contains(&"with sharing"));
        assert!(keywords("public class A { public | }").contains(&"static"));
        assert!(keywords("public class A { @IsTest | }").contains(&"private"));
        assert!(keywords("public class A { @AuraEnabled(cacheable=true) | }").contains(&"public"));
        assert!(keywords("public class A { void f() {} | }").contains(&"private"));
    }

    #[test]
    fn top_level_offers_sharing() {
        let k = keywords("|");
        assert!(k.contains(&"with sharing") && k.contains(&"public"));
        assert!(keywords("public |").contains(&"inherited sharing"));
        assert!(keywords("public with|").contains(&"with sharing"));
    }

    #[test]
    fn class_header_continuations() {
        assert_eq!(keywords("public class A |"), vec!["extends", "implements"]);
        assert_eq!(keywords("public interface A |"), vec!["extends"]);
        assert_eq!(keywords("public class A extends B |"), vec!["implements"]);
        assert_eq!(keywords("public with |"), vec!["sharing"]);
        assert_eq!(place("public class A extends |"), Some(Place::TypesOnly));
        assert_eq!(place("public class A implements |"), Some(Place::TypesOnly));
    }

    #[test]
    fn property_body_offers_accessors() {
        let k = keywords("public class A { public String s { | } }");
        assert_eq!(&k[..2], &["get", "set"]);
    }

    #[test]
    fn nothing_inside_strings_comments_or_declarations() {
        assert!(at("String s = 'new |';").is_none());
        assert!(at("// new |").is_none());
        assert!(at("/* if | */").is_none());
        assert!(at("class A { void f() { String | } }").is_none());
        assert!(at("class A { void f() { foo(a) | } }").is_none());
    }

    #[test]
    fn collection_initialiser_body_is_an_expression() {
        assert_eq!(place("class A { void f() { x = new List<Integer>{ | } }"), Some(Place::Expression));
    }
}
