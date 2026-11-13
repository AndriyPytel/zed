use crate::panel_kit::{error_editor, error_pane, set_error_text};
use crate::record_id::find_ids;
use crate::log_parser::{LogLine, LogTree, Node, parse};
use collections::HashSet;
use editor::{Editor, EditorEvent, HighlightKey, SelectionEffects};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle, Hsla,
    UniformListScrollHandle, Window, hsla, uniform_list,
};
use language::language_settings::SoftWrap;
use multi_buffer::{MultiBufferOffset, ToOffset};
use std::ops::Range;
use ui::{Checkbox, ListItem, ToggleState, prelude::*};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogMode {
    Raw,
    Tree,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Debug,
    Error,
    Query,
}

const TONES: [Tone; 3] = [Tone::Debug, Tone::Error, Tone::Query];

fn tone_of(event: &str) -> Option<Tone> {
    match event {
        "USER_DEBUG" => Some(Tone::Debug),
        "EXCEPTION_THROWN" | "FATAL_ERROR" => Some(Tone::Error),
        _ if event.starts_with("SOQL_") || event.starts_with("SOSL_") || event.starts_with("DML_") => {
            Some(Tone::Query)
        }
        _ => None,
    }
}

fn tone_color(tone: Tone, cx: &App) -> Hsla {
    match tone {
        Tone::Debug => hsla(174. / 360., 0.65, 0.5, 1.),
        Tone::Error => cx.theme().status().error,
        Tone::Query => cx.theme().colors().text_accent,
    }
}

/// Where `lines[index]` starts in the unfiltered raw text: the headline, then one entry per line.
fn line_offset(headline: &str, lines: &[LogLine], index: usize) -> usize {
    let head = if headline.is_empty() { 0 } else { headline.len() + 1 };
    head + lines.iter().take(index).map(|line| line.text().len() + 1).sum::<usize>()
}

pub enum LogEvent {
    OpenId(String),
}

pub struct LogView {
    editor: Entity<Editor>,
    error: Option<Entity<Editor>>,
    error_editor: Entity<Editor>,
    search: Entity<Editor>,
    headline: String,
    lines: Vec<LogLine>,
    tree: LogTree,
    collapsed: HashSet<usize>,
    rows: Vec<usize>,
    mode: LogMode,
    debug_only: bool,
    highlighting: bool,
    wrap: bool,
    match_offsets: Vec<usize>,
    current_match: usize,
    scroll: UniformListScrollHandle,
    id_ranges: Vec<Range<usize>>,
    modified_click: bool,
    focus_handle: FocusHandle,
    _subscription: gpui::Subscription,
    _selection_subscription: gpui::Subscription,
}

impl EventEmitter<LogEvent> for LogView {}

impl Focusable for LogView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl LogView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = Editor::multi_line(window, cx);
            editor.set_read_only(true);
            editor.set_show_line_numbers(false, cx);
            editor.set_show_wrap_guides(false, cx);
            editor.set_show_indent_guides(false, cx);
            editor.set_show_git_diff_gutter(false, cx);
            editor.set_show_code_actions(false, cx);
            editor.set_show_runnables(false, cx);
            editor.set_show_breakpoints(false, cx);
            editor.set_soft_wrap_mode(SoftWrap::None, cx);
            editor
        });
        let search = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("Search", window, cx);
            editor
        });
        let subscription = cx.subscribe_in(&search, window, |this, _, event, window, cx| {
            if matches!(event, EditorEvent::BufferEdited) {
                this.refresh(window, cx);
            }
        });
        let selection_subscription = cx.subscribe(&editor, |this, editor, event, cx| {
            if matches!(event, EditorEvent::SelectionsChanged { .. }) && std::mem::take(&mut this.modified_click) {
                this.open_id_at_cursor(&editor, cx);
            }
        });
        let error_editor = error_editor(window, cx);
        Self {
            editor,
            error: None,
            error_editor,
            search,
            headline: String::new(),
            lines: Vec::new(),
            tree: LogTree::default(),
            collapsed: HashSet::default(),
            rows: Vec::new(),
            mode: LogMode::Raw,
            debug_only: false,
            highlighting: true,
            wrap: false,
            match_offsets: Vec::new(),
            current_match: 0,
            scroll: UniformListScrollHandle::new(),
            id_ranges: Vec::new(),
            modified_click: false,
            focus_handle: cx.focus_handle(),
            _subscription: subscription,
            _selection_subscription: selection_subscription,
        }
    }

    pub fn set_log(&mut self, headline: &str, log: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.headline = headline.to_string();
        self.lines = parse(log);
        self.tree = LogTree::build(&self.lines);
        self.collapsed.clear();
        self.refresh(window, cx);
    }

    /// Clears the filters and puts the cursor at the start of `lines[index]`.
    pub fn reveal_line(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.debug_only = false;
        self.search.update(cx, |search, cx| search.set_text("", window, cx));
        self.mode = LogMode::Raw;
        self.refresh(window, cx);
        let start = line_offset(&self.headline, &self.lines, index);
        self.editor.update(cx, |editor, cx| {
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([MultiBufferOffset(start)..MultiBufferOffset(start)]);
            });
        });
    }

    pub fn set_error(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_log(&crate::panel_kit::short_error(message), "", window, cx);
        set_error_text(&self.error_editor, message, window, cx);
        self.error = Some(self.error_editor.clone());
    }

    pub fn set_message(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_log(message, "", window, cx);
    }

    fn open_id_at_cursor(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let (head, text) = editor.update(cx, |editor, cx| {
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let head: MultiBufferOffset = editor.selections.newest_anchor().head().to_offset(&snapshot);
            (head.0, snapshot.text())
        });
        if let Some(range) = self.id_ranges.iter().find(|range| range.start <= head && head <= range.end) {
            cx.emit(LogEvent::OpenId(text[range.clone()].to_string()));
        }
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).text(cx).to_lowercase()
    }

    fn line_visible(&self, line: &LogLine, query: &str) -> bool {
        if self.debug_only && line.event != "USER_DEBUG" {
            return false;
        }
        query.is_empty() || line.text().to_lowercase().contains(query)
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let filtering = self.debug_only || !query.is_empty();

        self.rows = if filtering {
            (0..self.tree.nodes.len())
                .filter(|&index| self.line_visible(&self.lines[self.tree.nodes[index].line], &query))
                .collect()
        } else {
            self.tree.visible(&self.collapsed)
        };

        let mut text = self.headline.clone();
        let mut spans: Vec<(Tone, Range<usize>)> = Vec::new();
        self.match_offsets.clear();
        for line in &self.lines {
            if !self.line_visible(line, &query) {
                continue;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            let start = text.len();
            let rendered = line.text();
            if !query.is_empty() {
                if let Some(at) = rendered.to_lowercase().find(&query) {
                    self.match_offsets.push(start + at);
                }
            }
            text.push_str(&rendered);
            if let Some(tone) = tone_of(&line.event) {
                spans.push((tone, start..text.len()));
            }
        }
        self.current_match = 0;
        self.id_ranges = find_ids(&text);

        let id_ranges = self.id_ranges.clone();
        let highlighting = self.highlighting;
        self.editor.update(cx, |editor, cx| {
            editor.set_text(text, window, cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            for (index, tone) in TONES.iter().enumerate() {
                editor.clear_highlights(HighlightKey::ConsoleAnsiHighlight(index), cx);
                if !highlighting {
                    continue;
                }
                let ranges = spans
                    .iter()
                    .filter(|(candidate, _)| candidate == tone)
                    .map(|(_, range)| snapshot.anchor_after(MultiBufferOffset(range.start))..snapshot.anchor_before(MultiBufferOffset(range.end)))
                    .collect::<Vec<_>>();
                if !ranges.is_empty() {
                    editor.highlight_text(
                        HighlightKey::ConsoleAnsiHighlight(index),
                        ranges,
                        HighlightStyle {
                            color: Some(tone_color(*tone, cx)),
                            ..Default::default()
                        },
                        cx,
                    );
                }
            }
            editor.clear_highlights(HighlightKey::ConsoleAnsiHighlight(TONES.len()), cx);
            let link_ranges = id_ranges
                .iter()
                .map(|range| snapshot.anchor_after(MultiBufferOffset(range.start))..snapshot.anchor_before(MultiBufferOffset(range.end)))
                .collect::<Vec<_>>();
            if !link_ranges.is_empty() {
                editor.highlight_text(
                    HighlightKey::ConsoleAnsiHighlight(TONES.len()),
                    link_ranges,
                    HighlightStyle {
                        color: Some(cx.theme().colors().text_accent),
                        underline: Some(gpui::UnderlineStyle {
                            thickness: px(1.),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    cx,
                );
            }
        });
        cx.notify();
    }

    fn step_match(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.match_offsets.is_empty() {
            return;
        }
        let count = self.match_offsets.len();
        self.current_match = if forward {
            (self.current_match + 1) % count
        } else {
            (self.current_match + count - 1) % count
        };
        let start = self.match_offsets[self.current_match];
        let length = self.query(cx).len();
        self.editor.update(cx, |editor, cx| {
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([MultiBufferOffset(start)..MultiBufferOffset(start + length)]);
            });
        });
    }

    fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        self.wrap = !self.wrap;
        let mode = if self.wrap { SoftWrap::EditorWidth } else { SoftWrap::None };
        self.editor.update(cx, |editor, cx| editor.set_soft_wrap_mode(mode, cx));
        cx.notify();
    }

    fn scroll_to_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            LogMode::Raw => {
                self.editor.update(cx, |editor, cx| {
                    editor.move_to_end(&editor::actions::MoveToEnd, window, cx)
                });
            }
            LogMode::Tree => self.scroll.scroll_to_bottom(),
        }
    }

    fn toggle_node(&mut self, node: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&node) {
            self.collapsed.insert(node);
        }
        self.refresh(window, cx);
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().colors().border;
        h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(border)
            .child(Icon::new(IconName::Filter).size(IconSize::Small).color(Color::Muted))
            .child(
                div()
                    .flex_1()
                    .min_w_20()
                    .px_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(border)
                    .child(self.search.clone()),
            )
            .child(
                Checkbox::new(
                    "log-debug-only",
                    ToggleState::from(self.debug_only),
                )
                .label("Debug Only")
                .label_size(LabelSize::Small)
                .on_click(cx.listener(|this, state: &ToggleState, window, cx| {
                    this.debug_only = state.selected();
                    this.refresh(window, cx);
                })),
            )
            .child(
                Checkbox::new("log-highlighting", ToggleState::from(self.highlighting))
                    .label("Highlighting")
                    .label_size(LabelSize::Small)
                    .on_click(cx.listener(|this, state: &ToggleState, window, cx| {
                        this.highlighting = state.selected();
                        this.refresh(window, cx);
                    })),
            )
    }

    fn render_side_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_8()
            .items_center()
            .py_1()
            .gap_1()
            .border_r_1()
            .border_color(cx.theme().colors().border)
            .child(
                IconButton::new("log-prev", IconName::ArrowUp)
                    .icon_size(IconSize::Small)
                    .tooltip(ui::Tooltip::text("Previous Match"))
                    .on_click(cx.listener(|this, _, window, cx| this.step_match(false, window, cx))),
            )
            .child(
                IconButton::new("log-next", IconName::ArrowDown)
                    .icon_size(IconSize::Small)
                    .tooltip(ui::Tooltip::text("Next Match"))
                    .on_click(cx.listener(|this, _, window, cx| this.step_match(true, window, cx))),
            )
            .child(
                IconButton::new("log-wrap", IconName::Return)
                    .icon_size(IconSize::Small)
                    .toggle_state(self.wrap)
                    .tooltip(ui::Tooltip::text("Soft-Wrap"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_wrap(cx))),
            )
            .child(
                IconButton::new("log-end", IconName::ArrowDownRight)
                    .icon_size(IconSize::Small)
                    .tooltip(ui::Tooltip::text("Scroll to End"))
                    .on_click(cx.listener(|this, _, window, cx| this.scroll_to_end(window, cx))),
            )
    }

    fn render_mode_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_1()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(cx.theme().colors().border)
            .child(
                Button::new("log-raw", "Raw")
                    .style(ButtonStyle::Subtle)
                    .toggle_state(self.mode == LogMode::Raw)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.mode = LogMode::Raw;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("log-tree", "Tree")
                    .style(ButtonStyle::Subtle)
                    .toggle_state(self.mode == LogMode::Tree)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.mode = LogMode::Tree;
                        cx.notify();
                    })),
            )
    }

    fn render_tree_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let filtering = self.debug_only || !self.query(cx).is_empty();
        let nodes: Vec<(usize, Node)> = range
            .filter_map(|row| self.rows.get(row).map(|&index| (index, self.tree.nodes[index].clone())))
            .collect();
        nodes
            .into_iter()
            .map(|(index, node)| {
                let line = &self.lines[node.line];
                let tone = tone_of(&line.event).filter(|_| self.highlighting);
                let first_line = line.rest.lines().next().unwrap_or("");
                let duration = node
                    .duration_nanos
                    .map(|nanos| format!("  {:.2} ms", nanos as f64 / 1_000_000.))
                    .unwrap_or_default();
                let label = if line.event.is_empty() {
                    line.rest.clone()
                } else {
                    format!("{}  {}  {}{}", line.time, line.event, first_line, duration)
                };
                let toggle = (!filtering && node.has_children).then(|| !self.collapsed.contains(&index));
                let mut text = Label::new(label).size(LabelSize::Small).single_line();
                if let Some(tone) = tone {
                    text = text.color(Color::Custom(tone_color(tone, cx)));
                }
                let id = find_ids(&line.rest).first().map(|range| line.rest[range.clone()].to_string());
                ListItem::new(("log-node", index))
                    .when_some(id, |item, id| {
                        item.on_click(cx.listener(move |_, _, _, cx| cx.emit(LogEvent::OpenId(id.clone()))))
                    })
                    .indent_level(if filtering { 0 } else { node.depth })
                    .indent_step_size(px(12.))
                    .toggle(toggle)
                    .on_toggle(cx.listener(move |this, _, window, cx| this.toggle_node(index, window, cx)))
                    .child(text)
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for LogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.mode {
            _ if self.error.is_some() => error_pane(&self.error_editor, cx).into_any_element(),
            LogMode::Raw => div()
                .size_full()
                .capture_any_mouse_down(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    this.modified_click = event.modifiers.secondary(cx);
                }))
                .child(self.editor.clone())
                .into_any_element(),
            LogMode::Tree => uniform_list(
                "log-tree-rows",
                self.rows.len(),
                cx.processor(|this, range: Range<usize>, _, cx| this.render_tree_rows(range, cx)),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element(),
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .bg(cx.theme().colors().editor_background)
            .child(self.render_toolbar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_side_toolbar(cx))
                    .child(div().flex_1().h_full().min_w_0().overflow_hidden().child(body)),
            )
            .child(self.render_mode_bar(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_starts_after_the_headline_and_the_lines_before_it() {
        let lines = parse("12:00:00.0 (1)|EXECUTION_STARTED\n12:00:00.0 (2)|USER_DEBUG|[1]|DEBUG|hi\nmore\n12:00:00.0 (3)|EXECUTION_FINISHED\n");
        let text = format!("head\n{}", lines.iter().map(LogLine::text).collect::<Vec<_>>().join("\n"));
        for (index, line) in lines.iter().enumerate() {
            assert!(text[line_offset("head", &lines, index)..].starts_with(&line.text()));
        }
    }
}
