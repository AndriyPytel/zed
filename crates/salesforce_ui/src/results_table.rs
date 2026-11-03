use crate::CopyCell;
use crate::record_id::is_id;
use crate::query_result::{QueryResult, TreeNode, visible_nodes};
use collections::HashSet;
use gpui::{
    App, ClipboardItem, ClickEvent, Context, DefiniteLength, Entity, EventEmitter, FocusHandle,
    Focusable, IntoElement, Render, Window, px, uniform_list,
};
use std::ops::Range;
use ui::{
    Button, ButtonStyle, ColumnWidthConfig, ListItem, RedistributableColumnsState,
    ResizableColumnsState, Table,
    TableInteractionState, TableResizeBehavior, prelude::*,
};

const MAX_FITTED_COLUMNS: usize = 6;
const WIDE_COLUMN_PX: f32 = 160.;
const MIN_COLUMN_REMS: f32 = 5.;

pub enum ResultsEvent {
    RowSelected(usize),
    OpenId(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Table,
    Tree,
}

pub struct ResultsTable {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    nodes: Vec<TreeNode>,
    collapsed: HashSet<usize>,
    visible: Vec<usize>,
    mode: Mode,
    show_mode_toggle: bool,
    link_ids: bool,
    selected: Option<(usize, usize)>,
    widths: Entity<RedistributableColumnsState>,
    wide_widths: Option<Entity<ResizableColumnsState>>,
    interaction: Entity<TableInteractionState>,
    tree_scroll: gpui::UniformListScrollHandle,
    focus_handle: FocusHandle,
}

impl EventEmitter<ResultsEvent> for ResultsTable {}

impl Focusable for ResultsTable {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn column_widths(count: usize, cx: &mut App) -> Entity<RedistributableColumnsState> {
    let fraction = 1.0 / count.max(1) as f32;
    cx.new(|_| {
        RedistributableColumnsState::new(
            count,
            vec![DefiniteLength::Fraction(fraction); count],
            vec![TableResizeBehavior::Resizable; count],
        )
    })
}

impl ResultsTable {
    pub fn new(show_mode_toggle: bool, cx: &mut Context<Self>) -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            nodes: Vec::new(),
            collapsed: HashSet::default(),
            visible: Vec::new(),
            mode: Mode::Table,
            show_mode_toggle,
            link_ids: false,
            selected: None,
            widths: column_widths(0, cx),
            wide_widths: None,
            interaction: cx.new(|cx| TableInteractionState::new(cx)),
            tree_scroll: gpui::UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn with_id_links(mut self) -> Self {
        self.link_ids = true;
        self
    }

    fn is_link(&self, value: &str) -> bool {
        self.link_ids && is_id(value)
    }

    pub fn set_result(&mut self, result: QueryResult, cx: &mut Context<Self>) {
        self.widths = column_widths(result.columns.len(), cx);
        let count = result.columns.len();
        self.wide_widths = (count > MAX_FITTED_COLUMNS).then(|| {
            cx.new(|_| {
                ResizableColumnsState::new(
                    count,
                    vec![px(WIDE_COLUMN_PX); count],
                    vec![TableResizeBehavior::MinSize(MIN_COLUMN_REMS); count],
                )
            })
        });
        self.columns = result.columns;
        self.rows = result.rows;
        self.collapsed = result
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.depth > 0 && node.has_children())
            .map(|(index, _)| index)
            .collect();
        self.visible = visible_nodes(&result.nodes, &self.collapsed);
        self.nodes = result.nodes;
        self.selected = None;
        cx.notify();
    }

    pub fn selected_row(&self) -> Option<usize> {
        self.selected.map(|(row, _)| row)
    }

    fn select_cell(&mut self, row: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some((row, column));
        self.focus_handle.focus(window, cx);
        cx.emit(ResultsEvent::RowSelected(row));
        cx.notify();
    }

    fn copy_cell(&mut self, _: &CopyCell, _: &mut Window, cx: &mut Context<Self>) {
        let text = match self.mode {
            Mode::Table => self
                .selected
                .and_then(|(row, column)| self.rows.get(row)?.get(column).cloned()),
            Mode::Tree => self.selected.and_then(|(index, _)| {
                let node = self.nodes.get(index)?;
                Some(node.value.clone().unwrap_or_else(|| node.label.clone()))
            }),
        };
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn toggle_node(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&index) {
            self.collapsed.insert(index);
        }
        self.visible = visible_nodes(&self.nodes, &self.collapsed);
        cx.notify();
    }

    fn render_table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let columns = self.columns.len();
        if columns == 0 {
            return div().into_any_element();
        }
        Table::new(columns)
            .interactable(&self.interaction)
            .striped()
            .width_config(match &self.wide_widths {
                Some(widths) => ColumnWidthConfig::Resizable(widths.clone()),
                None => ColumnWidthConfig::redistributable(self.widths.clone()),
            })
            .header(self.columns.clone())
            .uniform_list(
                "results-rows",
                self.rows.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|row| {
                            let values = this.rows.get(row)?;
                            Some(
                                values
                                    .iter()
                                    .enumerate()
                                    .map(|(column, value)| {
                                        let selected = this.selected == Some((row, column));
                                        let link = this.is_link(value);
                                        let id = value.clone();
                                        div()
                                            .id(("cell", row * 1024 + column))
                                            .size_full()
                                            .px_1()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .when(selected, |cell| {
                                                cell.bg(cx.theme().colors().element_selected)
                                            })
                                            .when(link, |cell| {
                                                cell.text_color(Color::Accent.color(cx))
                                                    .cursor_pointer()
                                                    .hover(|style| style.underline())
                                            })
                                            .on_click(cx.listener(
                                                move |this, _: &ClickEvent, window, cx| {
                                                    this.select_cell(row, column, window, cx);
                                                    if link {
                                                        cx.emit(ResultsEvent::OpenId(id.clone()));
                                                    }
                                                },
                                            ))
                                            .child(value.clone())
                                            .into_any_element()
                                    })
                                    .collect::<Vec<_>>(),
                            )
                        })
                        .collect()
                }),
            )
            .into_any_element()
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> impl IntoElement {
        uniform_list(
            "results-tree",
            self.visible.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|position| {
                        let index = *this.visible.get(position)?;
                        let node = this.nodes.get(index)?;
                        let selected = this.selected == Some((index, 0));
                        let expanded = !this.collapsed.contains(&index);
                        let link = node.value.as_deref().is_some_and(|value| this.is_link(value));
                        let id = node.value.clone().unwrap_or_default();
                        let text = match &node.value {
                            Some(value) => format!("{}: {value}", node.label),
                            None => node.label.clone(),
                        };
                        Some(
                            ListItem::new(("node", index))
                                .indent_level(node.depth)
                                .indent_step_size(px(14.))
                                .toggle_state(selected)
                                .when(node.has_children(), |item| {
                                    item.toggle(Some(expanded)).on_toggle(cx.listener(
                                        move |this, _, _, cx| this.toggle_node(index, cx),
                                    ))
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.selected = Some((index, 0));
                                    this.focus_handle.focus(window, cx);
                                    if link {
                                        cx.emit(ResultsEvent::OpenId(id.clone()));
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    Label::new(text)
                                        .size(LabelSize::Small)
                                        .when(link, |label| label.color(Color::Accent)),
                                ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.tree_scroll)
        .size_full()
    }
}

impl Render for ResultsTable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.mode;
        let body = match mode {
            Mode::Table => self.render_table(cx).into_any_element(),
            Mode::Tree => self.render_tree(cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .key_context("SalesforceResults")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::copy_cell))
            .child(div().flex_1().min_h_0().child(body))
            .when(self.show_mode_toggle, |this| {
                this.child(
                    h_flex()
                        .gap_1()
                        .p_1()
                        .child(
                            Button::new("results-mode-table", "Table")
                                .style(ButtonStyle::Subtle)
                                .toggle_state(mode == Mode::Table)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mode = Mode::Table;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("results-mode-tree", "Tree")
                                .style(ButtonStyle::Subtle)
                                .toggle_state(mode == Mode::Tree)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mode = Mode::Tree;
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
}
