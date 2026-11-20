use editor::{Editor, MultiBuffer};
use gpui::{AnyElement, Entity, Modifiers};
use markdown_preview::ViewMode;
use markdown_preview::markdown_preview_view::MarkdownPreviewView;
use svg_preview::svg_preview_view::SvgPreviewView;
use tabular_data_preview::TabularDataPreviewPane;
use ui::{Tooltip, prelude::*, text_for_keystroke};

use super::QuickActionBar;

enum PreviewTarget {
    Svg(Entity<MultiBuffer>),
    TabularData(Entity<Editor>),
}

impl QuickActionBar {
    fn render_markdown_view_mode_switch(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let active_item = self.active_item.as_ref()?;
        let current = match active_item.downcast::<MarkdownPreviewView>() {
            Some(view) if !view.read(cx).is_independent() => return None,
            Some(view) => view.read(cx).view_mode(),
            None => ViewMode::Editor,
        };
        let buttons = [
            (
                "markdown-mode-editor",
                IconName::FileCode,
                "Editor",
                ViewMode::Editor,
            ),
            (
                "markdown-mode-split",
                IconName::Split,
                "Editor and Preview",
                ViewMode::Split,
            ),
            (
                "markdown-mode-preview",
                IconName::Eye,
                "Preview",
                ViewMode::Preview,
            ),
        ];
        let colors = cx.theme().colors();
        Some(
            h_flex()
                .rounded_md()
                .border_1()
                .border_color(colors.border_variant)
                .children(buttons.map(|(id, icon, label, mode)| {
                    let workspace = self.workspace.clone();
                    let item = active_item.boxed_clone();
                    IconButton::new(id, icon)
                        .icon_size(IconSize::Small)
                        .style(ButtonStyle::Subtle)
                        .toggle_state(current == mode)
                        .tooltip(Tooltip::text(label))
                        .on_click(move |_, window, cx| {
                            workspace
                                .update(cx, |workspace, cx| {
                                    MarkdownPreviewView::set_item_view_mode(
                                        workspace,
                                        item.as_ref(),
                                        Some(mode),
                                        window,
                                        cx,
                                    )
                                })
                                .ok();
                        })
                }))
                .into_any_element(),
        )
    }

    pub fn render_preview_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Resolve against this toolbar's own pane item rather than the
        // workspace's focused item, so each pane's button reflects and
        // targets the content of the pane it belongs to.
        let active_item = self.active_item.as_ref()?;
        let editor = active_item.act_as::<Editor>(cx);

        if let Some(editor) = &editor
            && MarkdownPreviewView::is_markdown_file(editor, cx)
        {
            return self.render_markdown_view_mode_switch(cx);
        }

        let preview_target = if let Some(buffer) = active_item.act_as::<MultiBuffer>(cx)
            && SvgPreviewView::is_svg_file(&buffer, cx)
        {
            PreviewTarget::Svg(buffer)
        } else if let Some(editor) = editor
            && TabularDataPreviewPane::is_tabular_data_file(&editor, cx)
        {
            PreviewTarget::TabularData(editor)
        } else {
            return None;
        };

        let (button_id, tooltip_text, open_action_for_tooltip) = match &preview_target {
            PreviewTarget::Svg(_) => (
                "toggle-svg-preview",
                "Preview SVG",
                &svg_preview::OpenPreview as &dyn gpui::Action,
            ),
            PreviewTarget::TabularData(_) => (
                "toggle-tabular-preview",
                "Preview Tabular Data",
                &tabular_data_preview::OpenPreview as &dyn gpui::Action,
            ),
        };

        let alt_click = gpui::Keystroke {
            key: "click".into(),
            modifiers: Modifiers::alt(),
            ..Default::default()
        };

        let button = IconButton::new(button_id, IconName::Eye)
            .icon_size(IconSize::Small)
            .style(ButtonStyle::Subtle)
            .tooltip(move |_window, cx| {
                Tooltip::with_meta(
                    tooltip_text,
                    Some(open_action_for_tooltip),
                    format!(
                        "{} to open in a split",
                        text_for_keystroke(&alt_click.modifiers, &alt_click.key, cx)
                    ),
                    cx,
                )
            })
            .on_click({
                let workspace_handle = self.workspace.clone();
                let active_item = active_item.boxed_clone();
                move |_, window, cx| {
                    let Some(workspace) = workspace_handle.upgrade() else {
                        return;
                    };
                    workspace.update(cx, |workspace, cx| {
                        let Some(pane) = workspace.pane_for(active_item.as_ref()) else {
                            return;
                        };
                        let open_to_the_side = window.modifiers().alt;
                        match &preview_target {
                            PreviewTarget::Svg(buffer) => {
                                let buffer = buffer.clone();
                                if open_to_the_side {
                                    SvgPreviewView::open_preview_to_the_side_of_pane(
                                        workspace, buffer, pane, window, cx,
                                    );
                                } else {
                                    SvgPreviewView::open_preview_in_pane(
                                        workspace, buffer, pane, window, cx,
                                    );
                                }
                            }
                            PreviewTarget::TabularData(editor) => {
                                let editor = editor.clone();
                                if open_to_the_side {
                                    TabularDataPreviewPane::open_preview_to_the_side_of_pane(
                                        workspace, editor, pane, window, cx,
                                    );
                                } else {
                                    TabularDataPreviewPane::open_preview_in_pane(
                                        editor, pane, window, cx,
                                    );
                                }
                            }
                        }
                    });
                }
            });

        Some(button.into_any_element())
    }
}
