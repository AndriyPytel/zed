use editor::{Editor, EditorEvent};
use gpui::{
    App, ClickEvent, Context, DragMoveEvent, Entity, Focusable, IntoElement, Render, Subscription, Window, px,
};
use language::language_settings::SoftWrap;
use project::Project;
use std::path::PathBuf;
use ui::{ContextMenu, IconButton, Tab, TabBar, TabPosition, Tooltip, prelude::*, right_click_menu};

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

pub struct TabActions<T> {
    pub select: TabAction<T>,
    pub close: TabAction<T>,
    pub add: fn(&mut T, &mut Window, &mut Context<T>),
    pub start_rename: TabAction<T>,
    pub finish_rename: fn(&mut T, bool, &mut Window, &mut Context<T>),
}

impl<T> Clone for TabActions<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for TabActions<T> {}

/// The inline title editor of the tab being renamed; losing focus commits like Enter does.
pub struct TabRename {
    pub id: usize,
    pub editor: Entity<Editor>,
    _blur: Subscription,
}

impl TabRename {
    pub fn new<T: 'static>(
        id: usize,
        title: &str,
        finish: fn(&mut T, bool, &mut Window, &mut Context<T>),
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_text(title, window, cx);
            editor.select_all(&editor::actions::SelectAll, window, cx);
            editor
        });
        window.focus(&editor.focus_handle(cx), cx);
        let blur = cx.subscribe_in(&editor, window, move |this, _, event: &EditorEvent, window, cx| {
            if matches!(event, EditorEvent::Blurred) {
                finish(this, true, window, cx);
            }
        });
        Self { id, editor, _blur: blur }
    }

    pub fn text(&self, cx: &App) -> String {
        self.editor.read(cx).text(cx).trim().to_string()
    }
}

/// Inner tab strip. Double-click or the context menu renames a tab, Enter/Esc finish it; the trailing "+" adds one.
pub fn tab_strip<T: 'static>(
    prefix: &'static str,
    tabs: &[(usize, String)],
    active: usize,
    renaming: Option<&TabRename>,
    actions: TabActions<T>,
    cx: &mut Context<T>,
) -> impl IntoElement {
    let count = tabs.len();
    let TabActions { select, close, add, start_rename, finish_rename } = actions;
    let weak = cx.weak_entity();
    TabBar::new(prefix)
        .children(tabs.iter().enumerate().map(|(index, (id, title))| {
            let id = *id;
            let label = match renaming.filter(|rename| rename.id == id) {
                Some(rename) => div()
                    .w(px(140.))
                    .key_context("SalesforceTabRename")
                    .on_action(cx.listener(move |this, _: &menu::Confirm, window, cx| {
                        finish_rename(this, true, window, cx)
                    }))
                    .on_action(cx.listener(move |this, _: &menu::Cancel, window, cx| {
                        finish_rename(this, false, window, cx)
                    }))
                    .child(rename.editor.clone())
                    .into_any_element(),
                None => Label::new(title.clone()).size(LabelSize::Small).into_any_element(),
            };
            let tab = Tab::new((prefix, id))
                .position(if index == 0 {
                    TabPosition::First
                } else if index + 1 == count {
                    TabPosition::Last
                } else {
                    TabPosition::Middle(index.cmp(&active))
                })
                .toggle_state(index == active)
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        start_rename(this, id, window, cx);
                    } else {
                        select(this, index, window, cx);
                    }
                }))
                .child(label)
                .end_slot(
                    IconButton::new((prefix, id + 100_000), IconName::Close)
                        .icon_size(IconSize::XSmall)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            close(this, id, window, cx)
                        })),
                );
            let weak = weak.clone();
            right_click_menu((prefix, id + 200_000))
                .trigger(move |_, _, _| tab)
                .menu(move |window, cx| {
                    let rename_weak = weak.clone();
                    let close_weak = weak.clone();
                    ContextMenu::build(window, cx, move |menu, _, _| {
                        menu.entry("Rename", None, move |window, cx| {
                            rename_weak.update(cx, |this, cx| start_rename(this, id, window, cx)).ok();
                        })
                        .entry("Close", None, move |window, cx| {
                            close_weak.update(cx, |this, cx| close(this, id, window, cx)).ok();
                        })
                    })
                })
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
