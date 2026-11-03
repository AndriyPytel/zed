use editor::Editor;
use gpui::{App, Context, DragMoveEvent, Entity, IntoElement, Render, Window, px};
use language::language_settings::SoftWrap;
use project::Project;
use std::path::PathBuf;
use ui::{IconButton, Tab, TabBar, TabPosition, Tooltip, prelude::*};

pub fn working_directory(project: &gpui::Entity<Project>, cx: &App) -> PathBuf {
    project
        .read(cx)
        .visible_worktrees(cx)
        .next()
        .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_default()
}

#[derive(Clone)]
pub struct DraggedSplit;

impl Render for DraggedSplit {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// Two panes divided by a draggable handle. `set_ratio` receives the first pane's share of the
/// container (0.1..=0.9). Only one splitter per panel: the drag payload type is shared.
pub fn splitter<T: 'static>(
    id: &'static str,
    ratio: f32,
    vertical: bool,
    first: impl IntoElement,
    second: impl IntoElement,
    set_ratio: fn(&mut T, f32),
    cx: &mut Context<T>,
) -> impl IntoElement {
    let border = cx.theme().colors().border;
    let container = if vertical { v_flex() } else { h_flex() };
    let first_pane = div().min_w_0().min_h_0().overflow_hidden();
    let first_pane = if vertical {
        first_pane.w_full().h(gpui::relative(ratio))
    } else {
        first_pane.h_full().w(gpui::relative(ratio))
    };
    let handle = div().id((id, 0usize)).flex_none().bg(border);
    let handle = if vertical {
        handle.h(px(4.)).w_full().cursor_row_resize()
    } else {
        handle.w(px(4.)).h_full().cursor_col_resize()
    };
    container
        .id(id)
        .flex_1()
        .items_stretch()
        .min_h_0()
        .min_w_0()
        .on_drag_move::<DraggedSplit>(cx.listener(
            move |this, event: &DragMoveEvent<DraggedSplit>, _, cx| {
                let bounds = event.bounds;
                let value = if vertical {
                    (event.event.position.y - bounds.top()) / bounds.size.height
                } else {
                    (event.event.position.x - bounds.left()) / bounds.size.width
                };
                set_ratio(this, value.clamp(0.1, 0.9));
                cx.notify();
            },
        ))
        .child(first_pane.child(first))
        .child(handle.on_drag(DraggedSplit, |split, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| split.clone())
        }))
        .child(div().flex_1().min_w_0().min_h_0().overflow_hidden().child(second))
}

type TabAction<T> = fn(&mut T, usize, &mut Window, &mut Context<T>);

/// Inner tab strip. `select` receives the tab index, `close` the tab id; `add` makes the trailing "+".
pub fn tab_strip<T: 'static>(
    prefix: &'static str,
    tabs: &[(usize, String)],
    active: usize,
    select: TabAction<T>,
    close: TabAction<T>,
    add: fn(&mut T, &mut Window, &mut Context<T>),
    cx: &mut Context<T>,
) -> impl IntoElement {
    let count = tabs.len();
    TabBar::new(prefix)
        .children(tabs.iter().enumerate().map(|(index, (id, title))| {
            let id = *id;
            Tab::new((prefix, id))
                .position(if index == 0 {
                    TabPosition::First
                } else if index + 1 == count {
                    TabPosition::Last
                } else {
                    TabPosition::Middle(index.cmp(&active))
                })
                .toggle_state(index == active)
                .on_click(cx.listener(move |this, _, window, cx| select(this, index, window, cx)))
                .child(Label::new(title.clone()).size(LabelSize::Small))
                .end_slot(
                    IconButton::new((prefix, id + 100_000), IconName::Close)
                        .icon_size(IconSize::XSmall)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            close(this, id, window, cx)
                        })),
                )
        }))
        .end_child(
            IconButton::new((prefix, usize::MAX), IconName::Plus)
                .icon_size(IconSize::Small)
                .tooltip(Tooltip::text("New tab"))
                .on_click(cx.listener(move |this, _, window, cx| add(this, window, cx))),
        )
}

pub fn error_editor(window: &mut Window, cx: &mut App) -> Entity<Editor> {
    cx.new(|cx| {
        let mut editor = Editor::multi_line(window, cx);
        editor.set_read_only(true);
        editor.set_show_line_numbers(false, cx);
        editor.set_show_gutter(false, cx);
        editor.set_show_wrap_guides(false, cx);
        editor.set_show_indent_guides(false, cx);
        editor.set_soft_wrap_mode(SoftWrap::EditorWidth, cx);
        editor
    })
}

pub fn set_error_text(editor: &Entity<Editor>, message: &str, window: &mut Window, cx: &mut App) {
    editor.update(cx, |editor, cx| {
        editor.set_read_only(false);
        editor.set_text(message, window, cx);
        editor.set_read_only(true);
    });
}

pub fn error_pane(editor: &Entity<Editor>, cx: &App) -> impl IntoElement {
    v_flex()
        .size_full()
        .bg(cx.theme().colors().editor_background)
        .child(
            h_flex()
                .gap_1()
                .p_2()
                .child(Icon::new(IconName::XCircle).color(Color::Error))
                .child(Label::new("Error").color(Color::Error)),
        )
        .child(div().flex_1().min_h_0().px_2().child(editor.clone()))
}

pub fn short_error(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default();
    match line.char_indices().nth(120) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    }
}
