use crate::apex_soap::{CATEGORIES, LEVELS};
use gpui::{Context, Entity, EventEmitter, IntoElement, Render, Window};
use ui::{ButtonSize, ContextMenu, DropdownMenu, DropdownStyle, IconPosition, prelude::*};

pub const PRESETS: [&str; 4] = ["Default", "Debug only", "Finest", "None"];

pub type Levels = [usize; CATEGORIES.len()];

fn level_index(name: &str) -> usize {
    LEVELS.iter().position(|level| *level == name).unwrap_or(0)
}

pub fn preset_levels(preset: &str) -> Levels {
    let set = |levels: &mut Levels, label: &str, value: usize| {
        if let Some(index) = CATEGORIES.iter().position(|(l, _)| *l == label) {
            levels[index] = value;
        }
    };
    match preset {
        "Debug only" => {
            let mut levels = [level_index("NONE"); CATEGORIES.len()];
            set(&mut levels, "Apex Code", level_index("FINEST"));
            set(&mut levels, "System", level_index("DEBUG"));
            levels
        }
        "Finest" => [level_index("FINEST"); CATEGORIES.len()],
        "None" => [level_index("NONE"); CATEGORIES.len()],
        _ => {
            let mut levels = [level_index("INFO"); CATEGORIES.len()];
            set(&mut levels, "System", level_index("DEBUG"));
            set(&mut levels, "Apex Code", level_index("DEBUG"));
            levels
        }
    }
}

/// Everything the profile summary reads: code units, SOQL and the profiling events.
pub fn profile_levels() -> Levels {
    let mut levels = [level_index("NONE"); CATEGORIES.len()];
    for (label, level) in [("Apex Code", "FINEST"), ("Apex Profiling", "FINEST"), ("Database", "FINEST"), ("System", "DEBUG")] {
        if let Some(index) = CATEGORIES.iter().position(|(candidate, _)| *candidate == label) {
            levels[index] = level_index(level);
        }
    }
    levels
}

pub fn preset_for(levels: &Levels) -> &'static str {
    PRESETS
        .iter()
        .copied()
        .find(|preset| preset_levels(preset) == *levels)
        .unwrap_or("Custom")
}

pub struct LevelsChanged;

#[derive(Clone, Copy, PartialEq)]
pub enum Layout {
    Wrapped,
    Cells,
}

/// Preset dropdown plus one level dropdown per debug category, shared by Anonymous Apex, Log Analyzer and the logging modal.
pub struct LevelsRow {
    id: usize,
    layout: Layout,
    levels: Levels,
    preset: String,
    level_menus: Vec<Entity<ContextMenu>>,
    preset_menu: Entity<ContextMenu>,
}

impl EventEmitter<LevelsChanged> for LevelsRow {}

impl LevelsRow {
    pub fn new(id: usize, layout: Layout, levels: Levels, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let preset_menu = ContextMenu::build(window, cx, |menu, _, _| menu);
        let mut this = Self {
            id,
            layout,
            preset: preset_for(&levels).to_string(),
            levels,
            level_menus: Vec::new(),
            preset_menu,
        };
        this.rebuild_menus(window, cx);
        this
    }

    pub fn levels(&self) -> Levels {
        self.levels
    }

    pub fn set_levels(&mut self, levels: Levels, window: &mut Window, cx: &mut Context<Self>) {
        self.levels = levels;
        self.preset = preset_for(&levels).to_string();
        self.rebuild_menus(window, cx);
    }

    fn rebuild_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let levels = self.levels;
        self.level_menus = (0..CATEGORIES.len())
            .map(|category| {
                let this = this.clone();
                ContextMenu::build(window, cx, move |mut menu, _, _| {
                    for (level, name) in LEVELS.iter().enumerate() {
                        let this = this.clone();
                        menu = menu.toggleable_entry(
                            *name,
                            levels[category] == level,
                            IconPosition::Start,
                            None,
                            move |window, cx| {
                                this.update(cx, |row, cx| {
                                    let mut levels = row.levels;
                                    levels[category] = level;
                                    row.change(levels, window, cx);
                                })
                                .ok();
                            },
                        );
                    }
                    menu
                })
            })
            .collect();
        let current = self.preset.clone();
        self.preset_menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for preset in PRESETS {
                let this = this.clone();
                menu = menu.toggleable_entry(
                    preset,
                    current == preset,
                    IconPosition::Start,
                    None,
                    move |window, cx| {
                        this.update(cx, |row, cx| row.change(preset_levels(preset), window, cx)).ok();
                    },
                );
            }
            menu
        });
        cx.notify();
    }

    fn change(&mut self, levels: Levels, window: &mut Window, cx: &mut Context<Self>) {
        self.set_levels(levels, window, cx);
        cx.emit(LevelsChanged);
    }
}

impl Render for LevelsRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let wrapped = self.layout == Layout::Wrapped;
        let preset_label = if self.preset == "Default" { "Default (Standard)".to_string() } else { self.preset.clone() };
        let preset = DropdownMenu::new(("levels-preset", self.id), preset_label, self.preset_menu.clone())
            .style(DropdownStyle::Outlined)
            .trigger_size(ButtonSize::Compact);
        let dropdowns = self.level_menus.iter().enumerate().map(|(index, menu)| {
            let dropdown = DropdownMenu::new(
                ("levels-level", self.id * 100 + index),
                LEVELS[self.levels[index]],
                menu.clone(),
            )
            .style(DropdownStyle::Outlined)
            .trigger_size(ButtonSize::Compact);
            if wrapped {
                column(CATEGORIES[index].0, 1., 70., dropdown.full_width(true)).into_any_element()
            } else {
                div().w(px(CELL_WIDTH)).child(dropdown).into_any_element()
            }
        });
        if wrapped {
            h_flex()
                .w_full()
                .flex_wrap()
                .gap_x_2()
                .gap_y_1()
                .px_2()
                .pb_1()
                .child(column("Preset", 2., 140., preset.full_width(true)))
                .children(dropdowns)
                .into_any_element()
        } else {
            h_flex()
                .gap_1()
                .child(div().w(px(PRESET_WIDTH)).child(preset))
                .children(dropdowns)
                .into_any_element()
        }
    }
}

fn column(label: &'static str, grow: f32, min_width: f32, dropdown: impl IntoElement) -> impl IntoElement {
    v_flex()
        .flex_grow(grow)
        .flex_basis(px(min_width))
        .min_w(px(min_width))
        .flex_shrink_0()
        .child(Label::new(label).size(LabelSize::XSmall).color(Color::Muted))
        .child(dropdown)
}

pub const PRESET_WIDTH: f32 = 110.;
pub const CELL_WIDTH: f32 = 84.;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_round_trip_and_custom() {
        for preset in PRESETS {
            assert_eq!(preset_for(&preset_levels(preset)), preset);
        }
        let mut levels = preset_levels("Default");
        levels[0] = 1;
        assert_eq!(preset_for(&levels), "Custom");
    }

    #[test]
    fn profile_levels_trace_profiling_and_database_at_finest() {
        let levels = profile_levels();
        let level_of = |label: &str| LEVELS[levels[CATEGORIES.iter().position(|(candidate, _)| *candidate == label).unwrap()]];
        assert_eq!(level_of("Apex Profiling"), "FINEST");
        assert_eq!(level_of("Database"), "FINEST");
        assert_eq!(level_of("Callout"), "NONE");
    }
}
