use crate::generics::{self, BUILTIN_TYPES};
use crate::items::{Item, ItemKind, soql_items};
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

pub struct ApexAssistProvider {
    project: Entity<Project>,
}

impl ApexAssistProvider {
    pub fn new(project: Entity<Project>) -> Self {
        Self { project }
    }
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

fn refine_apex(responses: &mut [CompletionResponse], in_types: bool, member_access: bool) {
    for response in responses {
        if in_types {
            response.completions.retain(|c| match &c.source {
                CompletionSource::Lsp { lsp_completion, .. } => {
                    is_type_kind(lsp_completion.kind)
                        || (lsp_completion.kind == Some(CompletionItemKind::KEYWORD)
                            && BUILTIN_TYPES.iter().any(|t| t.eq_ignore_ascii_case(&lsp_completion.label)))
                }
                _ => true,
            });
        }
        if member_access {
            continue;
        }
        let mut seen_generic: Vec<String> = Vec::new();
        response.completions.sort_by_key(|c| {
            !matches!(&c.source, CompletionSource::Lsp { lsp_completion, .. } if is_type_kind(lsp_completion.kind))
        });
        response.completions.retain_mut(|c| {
            let CompletionSource::Lsp { lsp_completion, .. } = &mut c.source else {
                return true;
            };
            let Some(snippet) = generics::snippet_for(&lsp_completion.label) else {
                return true;
            };
            if seen_generic.iter().any(|s| s.eq_ignore_ascii_case(&lsp_completion.label)) {
                return false;
            }
            seen_generic.push(lsp_completion.label.clone());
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
        let Some(whole_document) = language_flavour(buffer.read(cx)) else {
            return inner;
        };
        let cwd: Option<PathBuf> = self
            .project
            .read(cx)
            .visible_worktrees(cx)
            .next()
            .map(|worktree| worktree.read(cx).abs_path().to_path_buf());
        let offset = buffer_position.to_offset(&snapshot);
        cx.background_spawn(async move {
            let mut responses = inner.await.unwrap_or_default();
            let text = snapshot.text();
            let context = soql::analyze(&text, offset, whole_document);
            let anchors = |range: Range<usize>| {
                snapshot.anchor_before(range.start)..snapshot.anchor_after(range.end)
            };
            let Some(context) = context else {
                let line_start = text[..offset].rfind('\n').map_or(0, |n| n + 1);
                let word_start = text[line_start..offset]
                    .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .map_or(line_start, |n| line_start + n + 1);
                let before = &text[line_start..word_start];
                let member_access = before.ends_with('.') || text[offset..].starts_with('<');
                refine_apex(&mut responses, generics::in_type_arguments(before), member_access);
                return Ok(responses);
            };
            if context.position == Position::Bind {
                return Ok(responses);
            }
            let server_id = server_id_of(&responses);
            let Some(cwd) = cwd else {
                return Ok(responses);
            };
            let items = match fetch(&context, &cwd).await {
                Ok(items) => items,
                Err(_) => return Ok(responses),
            };
            let range = anchors(context.prefix.start..offset);
            Ok(vec![CompletionResponse {
                completions: items.iter().map(|i| completion(i, range.clone(), server_id)).collect(),
                display_options: CompletionDisplayOptions::default(),
                is_incomplete: false,
            }])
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
        if (text == " " || text == ",") && language_flavour(buffer.read(cx)).is_some() {
            let snapshot = buffer.read(cx).snapshot();
            let offset = position.to_offset(&snapshot);
            let line_start = snapshot.point_to_offset(text::Point::new(snapshot.offset_to_point(offset).row, 0));
            let line: String = snapshot.text_for_range(line_start..offset).collect();
            if line.to_ascii_lowercase().contains("select") {
                let whole = language_flavour(buffer.read(cx)) == Some(true);
                if soql::analyze(&snapshot.text(), offset, whole).is_some() {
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

async fn fetch(context: &SoqlContext, cwd: &std::path::Path) -> Result<Vec<Item>> {
    let org = schema::target_org(cwd).await?;
    soql_items(context, &org, cwd).await
}
