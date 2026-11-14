use crate::apex::{self, Place};
use crate::generics::{self, BUILTIN_TYPES};
use crate::items::{Item, ItemKind, soql_items};
use crate::rank;
use crate::schema;
use crate::soql::{self, Context as SoqlContext, Position};
use anyhow::Result;
use editor::{CompletionContext, CompletionProvider};
use gpui::{App, AppContext as _, Context, Entity, Task, Window};
use language::{Buffer, CodeLabel, ToOffset};
use lsp::{CompletionItem, CompletionItemKind, InsertTextFormat, LanguageServerId};
use project::{Completion, CompletionDisplayOptions, CompletionIntent, CompletionResponse, CompletionSource, Project};
use std::cell::RefCell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use util::ResultExt as _;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flavour {
    Soql,
    Apex,
}

pub type OrgSource = Rc<dyn Fn(&App) -> Option<String>>;

struct Forced {
    flavour: Flavour,
    org: OrgSource,
}

pub struct ApexAssistProvider {
    project: Entity<Project>,
    forced: Option<Forced>,
}

impl ApexAssistProvider {
    pub fn new(project: Entity<Project>) -> Self {
        Self { project, forced: None }
    }

    pub fn forced(project: Entity<Project>, flavour: Flavour, org: OrgSource) -> Self {
        Self { project, forced: Some(Forced { flavour, org }) }
    }

    fn flavour(&self, buffer: &Buffer) -> Option<bool> {
        match &self.forced {
            Some(forced) => Some(forced.flavour == Flavour::Soql),
            None => language_flavour(buffer),
        }
    }
}

/// Typing decides the trigger: identifiers always, `.` `,` space and `<` only where a query or generic can continue, `@` and `[` in Apex.
pub fn triggers_on(text: &str, offset: usize, typed: char, whole_document: bool) -> bool {
    if typed.is_alphanumeric() || typed == '_' {
        return true;
    }
    let in_query = soql::analyze(text, offset, whole_document).is_some();
    let keyword_next = |after_word: bool| {
        !whole_document
            && !in_query
            && after_word
            && apex::analyze(text, offset).is_some_and(|c| c.place != Place::Member)
    };
    match typed {
        '.' => in_query,
        '@' => !whole_document && !apex::inside_literal(text, offset),
        '[' => !whole_document && apex::analyze(text, offset).is_some_and(|c| c.place == Place::Keywords),
        ',' | ' ' | '<' => {
            let line_start = text[..offset].rfind('\n').map_or(0, |n| n + 1);
            let before = &text[line_start..offset];
            let after_word = typed == ' '
                && before[..before.len().saturating_sub(1)]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_');
            in_query || generics::in_type_arguments(before) || keyword_next(after_word)
        }
        _ => false,
    }
}

fn snippet_completion(
    label: &str,
    display: String,
    new_text: Option<&str>,
    kind: CompletionItemKind,
    sort: String,
    range: Range<text::Anchor>,
    server_id: LanguageServerId,
    reopen: bool,
) -> Completion {
    let lsp_completion = CompletionItem {
        label: label.to_string(),
        kind: Some(kind),
        sort_text: Some(sort),
        filter_text: Some(label.to_string()),
        insert_text_format: new_text.map(|_| InsertTextFormat::SNIPPET),
        ..Default::default()
    };
    Completion {
        replace_range: range,
        new_text: new_text.unwrap_or(label).to_string(),
        label: CodeLabel::new(display, 0..label.len(), Vec::new()),
        documentation: None,
        source: CompletionSource::Lsp {
            insert_range: None,
            server_id,
            lsp_completion: Box::new(lsp_completion),
            lsp_defaults: None,
            resolved: true,
        },
        icon_path: None,
        icon_color: None,
        match_start: None,
        snippet_deduplication_key: None,
        insert_text_mode: None,
        confirm: reopen.then(retrigger),
        group: None,
    }
}

fn type_completions(
    prefix: &str,
    in_types: bool,
    after_new: bool,
    range: Range<text::Anchor>,
    server_id: LanguageServerId,
) -> Vec<Completion> {
    let lower = prefix.to_ascii_lowercase();
    BUILTIN_TYPES
        .iter()
        .filter(|name| in_types || generics::snippet_for(name).is_some())
        .filter(|name| name.to_ascii_lowercase().starts_with(&lower))
        .map(|name| {
            let snippet = if after_new { generics::constructor_snippet(name) } else { generics::snippet_for(name) };
            let display = if snippet.is_some() { format!("{name}<>") } else { name.to_string() };
            snippet_completion(name, display, snippet, CompletionItemKind::CLASS, format!("0_{name}"), range.clone(), server_id, snippet.is_some())
        })
        .collect()
}

fn annotation_completions(prefix: &str, range: Range<text::Anchor>, server_id: LanguageServerId) -> Vec<Completion> {
    let typed = Item {
        name: String::new(),
        detail: String::new(),
        insert: String::new(),
        kind: ItemKind::Keyword,
        sort: String::new(),
        retrigger: false,
    };
    let names: Vec<Item> = apex::ANNOTATIONS
        .iter()
        .map(|(label, _)| Item { name: label.to_string(), sort: format!("1_{label}"), ..typed.clone() })
        .collect();
    rank::rank(names, prefix)
        .into_iter()
        .filter_map(|item| {
            let (label, snippet) = apex::ANNOTATIONS.iter().find(|(l, _)| *l == item.name)?;
            Some(snippet_completion(label, label.to_string(), Some(snippet), CompletionItemKind::KEYWORD, item.sort, range.clone(), server_id, false))
        })
        .collect()
}

fn lsp_kind(kind: ItemKind) -> CompletionItemKind {
    match kind {
        ItemKind::Field => CompletionItemKind::FIELD,
        ItemKind::Relationship => CompletionItemKind::MODULE,
        ItemKind::Keyword => CompletionItemKind::KEYWORD,
        ItemKind::Operator => CompletionItemKind::OPERATOR,
        ItemKind::Function => CompletionItemKind::FUNCTION,
        ItemKind::Object => CompletionItemKind::CLASS,
        ItemKind::Value => CompletionItemKind::VALUE,
    }
}

fn completion(
    item: &Item,
    range: Range<text::Anchor>,
    server_id: LanguageServerId,
) -> Completion {
    let display = if item.detail.is_empty() {
        item.name.clone()
    } else {
        format!("{}  {}", item.name, item.detail)
    };
    let filter = 0..item.name.len();
    let lsp_completion = CompletionItem {
        label: item.name.clone(),
        kind: Some(lsp_kind(item.kind)),
        sort_text: Some(item.sort.clone()),
        filter_text: Some(item.name.clone()),
        ..Default::default()
    };
    Completion {
        replace_range: range,
        new_text: item.insert.clone(),
        label: CodeLabel::new(display, filter, Vec::new()),
        documentation: None,
        source: CompletionSource::Lsp {
            insert_range: None,
            server_id,
            lsp_completion: Box::new(lsp_completion),
            lsp_defaults: None,
            resolved: true,
        },
        icon_path: None,
        icon_color: None,
        match_start: None,
        snippet_deduplication_key: None,
        insert_text_mode: None,
        confirm: item.retrigger.then(retrigger),
        group: None,
    }
}

type Confirm = Arc<dyn Send + Sync + Fn(CompletionIntent, &mut Window, &mut App) -> bool>;

fn retrigger() -> Confirm {
    Arc::new(|_, _, _| true)
}

fn server_id_of(responses: &[CompletionResponse]) -> LanguageServerId {
    responses
        .iter()
        .flat_map(|r| &r.completions)
        .find_map(|c| c.source.server_id())
        .unwrap_or(LanguageServerId(0))
}

fn is_type_kind(kind: Option<CompletionItemKind>) -> bool {
    matches!(
        kind,
        Some(
            CompletionItemKind::CLASS
                | CompletionItemKind::INTERFACE
                | CompletionItemKind::ENUM
                | CompletionItemKind::STRUCT
        )
    )
}

fn is_variable_kind(kind: Option<CompletionItemKind>) -> bool {
    matches!(
        kind,
        Some(CompletionItemKind::VARIABLE | CompletionItemKind::FIELD | CompletionItemKind::PROPERTY)
    )
}

/// After `:` only Apex variables make sense; a standalone SOQL buffer has none.
fn bind_responses(mut responses: Vec<CompletionResponse>, whole_document: bool) -> Vec<CompletionResponse> {
    for response in &mut responses {
        response.completions.retain(|c| {
            !whole_document
                && matches!(&c.source, CompletionSource::Lsp { lsp_completion, .. } if is_variable_kind(lsp_completion.kind))
        });
    }
    responses
}

fn soql_responses(
    fetched: Result<Vec<Item>>,
    range: Range<text::Anchor>,
    server_id: LanguageServerId,
) -> Vec<CompletionResponse> {
    let Some(items) = fetched.log_err() else {
        return Vec::new();
    };
    vec![CompletionResponse {
        completions: items.iter().map(|i| completion(i, range.clone(), server_id)).collect(),
        display_options: CompletionDisplayOptions::default(),
        is_incomplete: true,
    }]
}

fn dedupe(responses: &mut [CompletionResponse]) {
    let mut seen = std::collections::HashSet::new();
    for response in responses {
        response
            .completions
            .retain(|c| seen.insert((c.label.text().to_string(), c.new_text.clone())));
    }
}

fn builtin_type_keyword(kind: Option<CompletionItemKind>, label: &str) -> bool {
    kind == Some(CompletionItemKind::KEYWORD) && BUILTIN_TYPES.iter().any(|t| t.eq_ignore_ascii_case(label))
}

fn refine_apex(responses: &mut [CompletionResponse], in_types: bool, place: Option<&Place>) {
    let types_only = in_types || matches!(place, Some(Place::New | Place::TypesOnly | Place::Members));
    let own_keywords = matches!(place, Some(Place::Statement | Place::Expression));
    let after_new = matches!(place, Some(Place::New));
    let replace_all = matches!(place, Some(Place::Annotation | Place::Keywords));
    let mut seen: Vec<String> = Vec::new();
    for response in responses {
        if replace_all {
            response.completions.clear();
            continue;
        }
        response.completions.retain(|c| match &c.source {
            CompletionSource::Lsp { lsp_completion, .. } => {
                let kind = lsp_completion.kind;
                if types_only {
                    is_type_kind(kind) || builtin_type_keyword(kind, &lsp_completion.label)
                } else if own_keywords {
                    kind != Some(CompletionItemKind::KEYWORD) || builtin_type_keyword(kind, &lsp_completion.label)
                } else {
                    true
                }
            }
            _ => !types_only,
        });
        if matches!(place, Some(Place::Member)) {
            continue;
        }
        response.completions.sort_by_key(|c| {
            !matches!(&c.source, CompletionSource::Lsp { lsp_completion, .. } if is_type_kind(lsp_completion.kind))
        });
        response.completions.retain_mut(|c| {
            let CompletionSource::Lsp { lsp_completion, .. } = &mut c.source else {
                return true;
            };
            let snippet = if after_new {
                generics::constructor_snippet(&lsp_completion.label)
            } else {
                generics::snippet_for(&lsp_completion.label)
            };
            let Some(snippet) = snippet else {
                return true;
            };
            if seen.iter().any(|label| label.eq_ignore_ascii_case(&lsp_completion.label)) {
                return false;
            }
            seen.push(lsp_completion.label.clone());
            let name = lsp_completion.label.clone();
            lsp_completion.insert_text_format = Some(InsertTextFormat::SNIPPET);
            lsp_completion.kind = Some(CompletionItemKind::CLASS);
            lsp_completion.sort_text = Some(format!("0_{name}"));
            c.new_text = snippet.to_string();
            c.label = CodeLabel::new(format!("{name}<>"), 0..name.len(), Vec::new());
            c.confirm = Some(retrigger());
            true
        });
    }
}

fn language_flavour(buffer: &Buffer) -> Option<bool> {
    let name = buffer.language()?.name();
    match name.as_ref() {
        "Apex" => Some(false),
        "SOQL" => Some(true),
        _ => None,
    }
}

impl CompletionProvider for ApexAssistProvider {
    fn completions(
        &self,
        buffer: &Entity<Buffer>,
        buffer_position: text::Anchor,
        trigger: CompletionContext,
        window: &mut Window,
        cx: &mut Context<editor::Editor>,
    ) -> Task<Result<Vec<CompletionResponse>>> {
        let inner = self.project.completions(buffer, buffer_position, trigger, window, cx);
        let snapshot = buffer.read(cx).snapshot();
        let Some(whole_document) = self.flavour(buffer.read(cx)) else {
            return inner;
        };
        let forced_org = self.forced.as_ref().map(|forced| (forced.org)(cx));
        let synthesize_types = matches!(&self.forced, Some(f) if f.flavour == Flavour::Apex);
        let cwd: Option<PathBuf> = self
            .project
            .read(cx)
            .visible_worktrees(cx)
            .next()
            .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from));
        let offset = buffer_position.to_offset(&snapshot);
        cx.background_spawn(async move {
            let mut responses = inner.await.unwrap_or_default();
            let text = snapshot.text();
            let context = soql::analyze(&text, offset, whole_document);
            let anchors = |range: Range<usize>| {
                snapshot.anchor_before(range.start)..snapshot.anchor_after(range.end)
            };
            let Some(context) = context else {
                if whole_document {
                    return Ok(Vec::new());
                }
                let line_start = text[..offset].rfind('\n').map_or(0, |n| n + 1);
                let word_start = text[line_start..offset]
                    .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .map_or(line_start, |n| line_start + n + 1);
                let before = &text[line_start..word_start];
                let in_types = generics::in_type_arguments(before);
                let apex_context = if in_types || before.ends_with('.') || text[offset..].starts_with('<') {
                    None
                } else {
                    apex::analyze(&text, offset)
                };
                let member_access = before.ends_with('.') || text[offset..].starts_with('<');
                let place = if member_access { Some(Place::Member) } else { apex_context.as_ref().map(|c| c.place.clone()) };
                refine_apex(&mut responses, in_types, place.as_ref());
                let prefix = &text[word_start..offset];
                let range = anchors(word_start..offset);
                let server_id = server_id_of(&responses);
                let mut incomplete = false;
                let mut extra: Vec<Completion> = Vec::new();
                if let Some(apex_context) = &apex_context {
                    let best_other = responses
                        .iter()
                        .flat_map(|r| &r.completions)
                        .filter_map(|c| rank::tier(prefix, c.label.filter_text()))
                        .min();
                    let keywords = apex_context
                        .keywords
                        .iter()
                        .map(|word| {
                            let terminal = apex::is_terminal(word);
                            let paren = apex::opens_parenthesis(word);
                            Item {
                                name: word.to_string(),
                                detail: String::new(),
                                insert: if terminal { word.to_string() } else if paren { format!("{word} (") } else { format!("{word} ") },
                                kind: ItemKind::Keyword,
                                sort: format!("3_{word}"),
                                retrigger: !terminal && !paren,
                            }
                        })
                        .collect::<Vec<_>>();
                    let keywords = rank::rank(keywords, prefix)
                        .into_iter()
                        .filter(|k| best_other.is_none_or(|b| rank::tier(prefix, &k.name).is_some_and(|t| t <= b)));
                    extra.extend(keywords.map(|i| completion(&i, range.clone(), server_id)));
                    match apex_context.place {
                        Place::Annotation => extra.extend(annotation_completions(prefix, range.clone(), server_id)),
                        Place::New => extra.extend(type_completions(prefix, false, true, range.clone(), server_id)),
                        _ => {}
                    }
                    incomplete = true;
                } else if synthesize_types && !member_access {
                    extra = type_completions(prefix, in_types, false, range.clone(), server_id);
                }
                if !extra.is_empty() || incomplete {
                    responses.push(CompletionResponse {
                        completions: extra,
                        display_options: CompletionDisplayOptions::default(),
                        is_incomplete: incomplete,
                    });
                }
                dedupe(&mut responses);
                return Ok(responses);
            };
            if context.position == Position::Bind {
                return Ok(bind_responses(responses, whole_document));
            }
            let server_id = server_id_of(&responses);
            let Some(cwd) = cwd else {
                return Ok(Vec::new());
            };
            let typed = text[context.prefix.start..offset].to_string();
            let fetched = fetch(&context, &typed, forced_org, &cwd)
                .await
                .map(|items| rank::rank(items, &typed));
            Ok(soql_responses(fetched, anchors(context.prefix.start..offset), server_id))
        })
    }

    fn resolve_completions(
        &self,
        buffer: Entity<Buffer>,
        completion_indices: Vec<usize>,
        completions: Rc<RefCell<Box<[Completion]>>>,
        cx: &mut Context<editor::Editor>,
    ) -> Task<Result<bool>> {
        self.project.resolve_completions(buffer, completion_indices, completions, cx)
    }

    fn apply_additional_edits_for_completion(
        &self,
        buffer: Entity<Buffer>,
        completions: Rc<RefCell<Box<[Completion]>>>,
        completion_index: usize,
        push_to_history: bool,
        all_commit_ranges: Vec<Range<text::Anchor>>,
        cx: &mut Context<editor::Editor>,
    ) -> Task<Result<Option<language::Transaction>>> {
        self.project.apply_additional_edits_for_completion(
            buffer,
            completions,
            completion_index,
            push_to_history,
            all_commit_ranges,
            cx,
        )
    }

    fn is_completion_trigger(
        &self,
        buffer: &Entity<Buffer>,
        position: text::Anchor,
        text: &str,
        trigger_in_words: bool,
        cx: &mut Context<editor::Editor>,
    ) -> bool {
        if let Some(whole) = self.flavour(buffer.read(cx)).filter(|_| self.forced.is_some()) {
            let snapshot = buffer.read(cx).snapshot();
            let offset = position.to_offset(&snapshot);
            let mut chars = text.chars();
            return match (chars.next(), chars.next()) {
                (Some(typed), None) => triggers_on(&snapshot.text(), offset, typed, whole),
                _ => false,
            };
        }
        if let Some(whole) = language_flavour(buffer.read(cx)) {
            let mut chars = text.chars();
            if let (Some(typed @ (' ' | ',' | '@' | '[' | '<')), None) = (chars.next(), chars.next()) {
                let snapshot = buffer.read(cx).snapshot();
                let offset = position.to_offset(&snapshot);
                if triggers_on(&snapshot.text(), offset, typed, whole) {
                    return true;
                }
            }
        }
        self.project.is_completion_trigger(buffer, position, text, trigger_in_words, cx)
    }

    fn sort_completions(&self) -> bool {
        true
    }

    fn filter_completions(&self) -> bool {
        true
    }
}

async fn fetch(context: &SoqlContext, typed: &str, forced_org: Option<Option<String>>, cwd: &std::path::Path) -> Result<Vec<Item>> {
    let org = match forced_org {
        Some(Some(org)) => org,
        Some(None) => return Ok(Vec::new()),
        None => schema::target_org(cwd).await?,
    };
    soql_items(context, typed, &org, cwd).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_end(text: &str, whole: bool) -> bool {
        let typed = text.chars().last().unwrap();
        triggers_on(text, text.len(), typed, whole)
    }

    #[test]
    fn identifiers_always_trigger() {
        assert!(at_end("SELECT I", true));
        assert!(at_end("List", false));
    }

    #[test]
    fn dot_comma_and_space_trigger_inside_a_query() {
        assert!(at_end("SELECT Id FROM Contact WHERE Account.", true));
        assert!(at_end("SELECT Id,", true));
        assert!(at_end("SELECT Id ", true));
        assert!(at_end("List<Account> a = [SELECT Id, ", false));
    }

    #[test]
    fn plain_apex_punctuation_does_not_trigger() {
        assert!(!at_end("system.", false));
        assert!(!at_end("Integer a = 1, ", false));
        assert!(!at_end("System.debug(1);", false));
    }

    #[test]
    fn apex_keywords_trigger_on_at_bracket_and_space_after_a_word() {
        assert!(at_end("public class A { @", false));
        assert!(at_end("void f() { x = [", false));
        assert!(at_end("void f() { Object o = new ", false));
        assert!(at_end("void f() { return ", false));
        assert!(at_end("public ", false));
        assert!(!at_end("void f() { Integer a = ", false));
        assert!(!at_end("class A {\n    ", false));
        assert!(!at_end("void f() { arr[", false));
    }

    #[test]
    fn generic_arguments_trigger_on_comma_and_angle() {
        assert!(at_end("Map<", false));
        assert!(at_end("Map<String, ", false));
    }

    fn lsp_response(kinds: &[CompletionItemKind]) -> Vec<CompletionResponse> {
        let anchor = text::Anchor::min_for_buffer(text::BufferId::new(1).unwrap());
        let completions = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| {
                snippet_completion(&format!("item{index}"), format!("item{index}"), None, *kind, String::new(), anchor..anchor, LanguageServerId(0), false)
            })
            .collect();
        vec![CompletionResponse { completions, display_options: CompletionDisplayOptions::default(), is_incomplete: false }]
    }

    fn labels(responses: &[CompletionResponse]) -> Vec<String> {
        responses.iter().flat_map(|r| &r.completions).map(|c| c.new_text.clone()).collect()
    }

    #[test]
    fn bind_in_apex_keeps_only_variables_from_the_language_server() {
        let responses = lsp_response(&[
            CompletionItemKind::VARIABLE,
            CompletionItemKind::CLASS,
            CompletionItemKind::KEYWORD,
            CompletionItemKind::FIELD,
            CompletionItemKind::PROPERTY,
        ]);
        assert_eq!(labels(&bind_responses(responses, false)), vec!["item0", "item3", "item4"]);
    }

    #[test]
    fn bind_in_a_soql_file_keeps_nothing() {
        let responses = lsp_response(&[CompletionItemKind::VARIABLE]);
        assert!(labels(&bind_responses(responses, true)).is_empty());
    }

    #[test]
    fn failed_lookup_gives_no_completions_instead_of_apex_ones() {
        let anchor = text::Anchor::min_for_buffer(text::BufferId::new(1).unwrap());
        let failed = soql_responses(Err(anyhow::anyhow!("no FROM object")), anchor..anchor, LanguageServerId(0));
        assert!(failed.is_empty());
    }

    #[test]
    fn fetched_items_become_one_incomplete_response() {
        let anchor = text::Anchor::min_for_buffer(text::BufferId::new(1).unwrap());
        let item = Item {
            name: "Name".into(),
            detail: String::new(),
            insert: "Name".into(),
            kind: ItemKind::Field,
            sort: String::new(),
            retrigger: false,
        };
        let responses = soql_responses(Ok(vec![item]), anchor..anchor, LanguageServerId(0));
        assert_eq!(responses.len(), 1);
        assert!(responses[0].is_incomplete);
        assert_eq!(labels(&responses), vec!["Name"]);
    }

    #[test]
    fn synthetic_types_follow_the_prefix() {
        let anchor = text::Anchor::min_for_buffer(text::BufferId::new(1).unwrap());
        let names = |prefix: &str, in_types: bool| {
            type_completions(prefix, in_types, false, anchor..anchor, LanguageServerId(0))
                .into_iter()
                .map(|c| c.new_text)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("Li", false), vec!["List<$1>$0"]);
        assert_eq!(names("Str", true), vec!["String"]);
        assert!(names("Str", false).is_empty());
    }
}
