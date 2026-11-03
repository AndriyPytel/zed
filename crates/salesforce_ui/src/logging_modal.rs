use crate::levels::{Layout, Levels, LevelsChanged, LevelsRow, preset_levels};
use crate::logging::{
    self, DebugLevelRecord, LOG_TYPES, MAX_TRACE, TraceFlagRecord, UserRecord, log_type_label,
};
use crate::org::{Org, load_orgs};
use crate::panel_kit::working_directory;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use collections::HashMap;
use editor::{Editor, EditorEvent};
use gpui::{
    Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render,
    Subscription, Task, TextStyleRefinement, Window, px, relative,
};
use project::Project;
use ui::{ButtonSize, ContextMenu, DropdownMenu, DropdownStyle, IconPosition, Tooltip, prelude::*};
use util::ResultExt;
use workspace::{ModalView, Workspace};

const TIME_FORMAT: &str = "%Y-%m-%d %H:%M";
const NAME_WIDTH: f32 = 160.;
const CELL_INSET: f32 = 5.;
const TYPE_WIDTH: f32 = 130.;
const ENTITY_WIDTH: f32 = 280.;
const CREATED_BY_WIDTH: f32 = 160.;
const DATE_WIDTH: f32 = 150.;
const LEVEL_WIDTH: f32 = 220.;

fn column(width: f32) -> gpui::Div {
    div().w(px(width)).flex_none().overflow_hidden()
}

fn heading(label: &'static str, width: f32) -> impl IntoElement {
    column(width).pl(px(CELL_INSET)).child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
}

fn text_cell(width: f32, text: String) -> impl IntoElement {
    column(width).pl(px(CELL_INSET)).child(Label::new(text).truncate())
}

pub fn open(workspace: &mut Workspace, org: Option<Org>, window: &mut Window, cx: &mut Context<Workspace>) {
    let project = workspace.project().clone();
    workspace.toggle_modal(window, cx, move |window, cx| LoggingModal::new(project, org, window, cx));
}

fn format_local(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local).format(TIME_FORMAT).to_string()
}

fn parse_local(text: &str) -> Option<DateTime<Utc>> {
    let naive = NaiveDateTime::parse_from_str(text.trim(), TIME_FORMAT).ok()?;
    Some(Local.from_local_datetime(&naive).single()?.with_timezone(&Utc))
}

fn valid_developer_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.ends_with('_')
        && !name.contains("__")
}

struct LevelRow {
    uid: usize,
    id: Option<String>,
    name: Entity<Editor>,
    levels: Entity<LevelsRow>,
    original: Option<(String, Levels)>,
    error: Option<String>,
    _subscriptions: [Subscription; 2],
}

struct FlagRow {
    uid: usize,
    id: Option<String>,
    log_type: String,
    type_menu: Entity<ContextMenu>,
    entity_id: String,
    entity_name: String,
    created_by: String,
    start: Option<DateTime<Utc>>,
    expiration: Entity<Editor>,
    level_uid: Option<usize>,
    level_menu: Entity<ContextMenu>,
    original: Option<(String, Option<usize>)>,
    error: Option<String>,
    _subscription: Subscription,
}

struct UserPicker {
    filter: Entity<Editor>,
    _subscription: Subscription,
}

struct LevelPlan {
    uid: usize,
    id: Option<String>,
    name: String,
    levels: Levels,
}

struct FlagPlan {
    uid: usize,
    id: Option<String>,
    entity_id: String,
    log_type: String,
    expiration: DateTime<Utc>,
    level_uid: usize,
}

struct Plan {
    delete_flags: Vec<String>,
    delete_levels: Vec<String>,
    known_levels: HashMap<usize, String>,
    levels: Vec<LevelPlan>,
    flags: Vec<FlagPlan>,
}

#[derive(Default)]
struct Outcome {
    general: Vec<String>,
    levels: Vec<(usize, Result<String, String>)>,
    flags: Vec<(usize, Result<String, String>)>,
}

async fn apply(mut plan: Plan, username: String, cwd: std::path::PathBuf) -> Outcome {
    let mut outcome = Outcome::default();
    for id in &plan.delete_flags {
        if let Err(error) = logging::delete_record("TraceFlag", id, &username, &cwd).await {
            outcome.general.push(error.to_string());
        }
    }
    for id in &plan.delete_levels {
        if let Err(error) = logging::delete_record("DebugLevel", id, &username, &cwd).await {
            outcome.general.push(error.to_string());
        }
    }
    for level in &plan.levels {
        let values = logging::level_record_values(&level.name, &level.levels);
        let result = match &level.id {
            Some(id) => logging::update_record("DebugLevel", id, &values, &username, &cwd)
                .await
                .map(|_| id.clone()),
            None => logging::create_record("DebugLevel", &values, &username, &cwd).await,
        };
        if let Ok(id) = &result {
            plan.known_levels.insert(level.uid, id.clone());
        }
        outcome.levels.push((level.uid, result.map_err(|error| error.to_string())));
    }
    for flag in &plan.flags {
        let Some(level_id) = plan.known_levels.get(&flag.level_uid) else {
            outcome.flags.push((flag.uid, Err("The debug level was not saved".to_string())));
            continue;
        };
        let values = format!("DebugLevelId={level_id} ExpirationDate={}", logging::format_time(flag.expiration));
        let result = match &flag.id {
            Some(id) => logging::update_record("TraceFlag", id, &values, &username, &cwd)
                .await
                .map(|_| id.clone()),
            None => {
                let values = format!("TracedEntityId={} LogType={} {values}", flag.entity_id, flag.log_type);
                logging::create_record("TraceFlag", &values, &username, &cwd).await
            }
        };
        outcome.flags.push((flag.uid, result.map_err(|error| error.to_string())));
    }
    outcome
}

pub struct LoggingModal {
    project: Entity<Project>,
    org: Option<Org>,
    status: Option<String>,
    failed: bool,
    levels: Vec<LevelRow>,
    flags: Vec<FlagRow>,
    users: Vec<UserRecord>,
    deleted_levels: Vec<String>,
    deleted_flags: Vec<String>,
    selected_level: Option<usize>,
    selected_flag: Option<usize>,
    picker: Option<UserPicker>,
    next_uid: usize,
    busy: bool,
    task: Option<Task<()>>,
    focus_handle: FocusHandle,
}

impl EventEmitter<DismissEvent> for LoggingModal {}
impl ModalView for LoggingModal {}

impl Focusable for LoggingModal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn editor(text: &str, placeholder: &str, window: &mut Window, cx: &mut Context<LoggingModal>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut editor = Editor::single_line(window, cx);
        editor.set_placeholder_text(placeholder, window, cx);
        editor.set_text(text, window, cx);
        editor
    })
}

impl LoggingModal {
    fn new(project: Entity<Project>, org: Option<Org>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            project,
            org,
            status: Some("Loading…".to_string()),
            failed: false,
            levels: Vec::new(),
            flags: Vec::new(),
            users: Vec::new(),
            deleted_levels: Vec::new(),
            deleted_flags: Vec::new(),
            selected_level: None,
            selected_flag: None,
            picker: None,
            next_uid: 1,
            busy: false,
            task: None,
            focus_handle: cx.focus_handle(),
        };
        window.focus(&this.focus_handle, cx);
        this.reload(window, cx);
        this
    }

    fn title(&self) -> String {
        match &self.org {
            Some(org) => format!("Configure Logging for '{}'", org.alias.as_deref().unwrap_or(&org.username)),
            None => "Configure Logging".to_string(),
        }
    }

    fn uid(&mut self) -> usize {
        self.next_uid += 1;
        self.next_uid
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = working_directory(&self.project, cx);
        let known = self.org.clone();
        self.status = Some("Loading…".to_string());
        self.failed = false;
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let org = match known {
                        Some(org) => org,
                        None => {
                            let list = load_orgs(&cwd).await?;
                            list.default
                                .and_then(|index| list.orgs.get(index).cloned())
                                .ok_or_else(|| anyhow::anyhow!("No default org"))?
                        }
                    };
                    let data = logging::load(&org.username, &cwd).await?;
                    anyhow::Ok((org, data))
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.task = None;
                match loaded {
                    Ok((org, data)) => {
                        this.org = Some(org);
                        this.populate(data, window, cx);
                        this.status = None;
                    }
                    Err(error) => {
                        this.status = Some(error.to_string());
                        this.failed = true;
                    }
                }
                cx.notify();
            })
            .log_err();
        }));
        cx.notify();
    }

    fn populate(&mut self, data: logging::LoggingData, window: &mut Window, cx: &mut Context<Self>) {
        self.levels.clear();
        self.flags.clear();
        self.deleted_levels.clear();
        self.deleted_flags.clear();
        self.selected_level = None;
        self.selected_flag = None;
        self.users = data.users;
        let mut level_uids: HashMap<String, usize> = HashMap::default();
        for record in &data.levels {
            let uid = self.push_level(Some(record), window, cx);
            level_uids.insert(record.id.clone(), uid);
        }
        for record in &data.flags {
            let level_uid = level_uids.get(&record.debug_level_id).copied();
            self.push_flag(Some(record), None, level_uid, window, cx);
        }
        self.rebuild_menus(window, cx);
    }

    fn push_level(&mut self, record: Option<&DebugLevelRecord>, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let uid = self.uid();
        let levels = record.map(|record| record.levels).unwrap_or_else(|| preset_levels("Default"));
        let name = editor(record.map(|record| record.name.as_str()).unwrap_or_default(), "Name", window, cx);
        let row = cx.new(|cx| LevelsRow::new(uid, Layout::Cells, levels, window, cx));
        let name_subscription = cx.subscribe_in(&name, window, |this, _, event: &EditorEvent, window, cx| {
            if matches!(event, EditorEvent::Edited { .. }) {
                this.rebuild_menus(window, cx);
            }
        });
        let levels_subscription = cx.subscribe_in(&row, window, |_, _, _: &LevelsChanged, _, cx| cx.notify());
        self.levels.push(LevelRow {
            uid,
            id: record.map(|record| record.id.clone()),
            name,
            levels: row,
            original: record.map(|record| (record.name.clone(), record.levels)),
            error: None,
            _subscriptions: [name_subscription, levels_subscription],
        });
        uid
    }

    fn push_flag(
        &mut self,
        record: Option<&TraceFlagRecord>,
        user: Option<&UserRecord>,
        level_uid: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let uid = self.uid();
        let expiration_time = record
            .and_then(|record| record.expiration)
            .unwrap_or_else(|| Utc::now() + chrono::Duration::hours(1));
        let text = format_local(expiration_time);
        let expiration = editor(&text, TIME_FORMAT, window, cx);
        let subscription = cx.subscribe_in(&expiration, window, |this, _, event: &EditorEvent, _, cx| {
            if matches!(event, EditorEvent::Edited { .. }) {
                this.refresh_expired_styles(cx);
            }
        });
        let menu = ContextMenu::build(window, cx, |menu, _, _| menu);
        self.flags.push(FlagRow {
            uid,
            id: record.map(|record| record.id.clone()),
            log_type: record.map(|record| record.log_type.clone()).unwrap_or_else(|| "USER_DEBUG".to_string()),
            type_menu: menu.clone(),
            entity_id: record
                .map(|record| record.entity_id.clone())
                .or_else(|| user.map(|user| user.id.clone()))
                .unwrap_or_default(),
            entity_name: record
                .map(|record| record.entity_name.clone())
                .or_else(|| user.map(|user| user.name.clone()))
                .unwrap_or_default(),
            created_by: record.map(|record| record.created_by.clone()).unwrap_or_default(),
            start: record.and_then(|record| record.start).or_else(|| Some(Utc::now())),
            expiration,
            level_uid,
            level_menu: menu,
            original: record.map(|_| (text, level_uid)),
            error: None,
            _subscription: subscription,
        });
        self.refresh_expired_styles(cx);
    }

    fn refresh_expired_styles(&self, cx: &mut Context<Self>) {
        let error = cx.theme().status().error;
        let now = Utc::now();
        for flag in &self.flags {
            let expired = parse_local(&flag.expiration.read(cx).text(cx)).is_some_and(|time| time < now);
            flag.expiration.update(cx, |editor, cx| {
                editor.set_text_style_refinement(TextStyleRefinement {
                    color: expired.then_some(error),
                    ..Default::default()
                });
                cx.notify();
            });
        }
    }

    fn rebuild_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<(usize, String)> = self
            .levels
            .iter()
            .map(|level| (level.uid, level.name.read(cx).text(cx).trim().to_string()))
            .collect();
        let this = cx.entity().downgrade();
        for flag in &mut self.flags {
            let flag_uid = flag.uid;
            let current = flag.level_uid;
            let names = names.clone();
            let weak = this.clone();
            flag.level_menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
                for (uid, name) in names {
                    let weak = weak.clone();
                    menu = menu.toggleable_entry(
                        if name.is_empty() { "<unnamed>".to_string() } else { name },
                        current == Some(uid),
                        IconPosition::Start,
                        None,
                        move |_, cx| {
                            weak.update(cx, |this, cx| {
                                if let Some(flag) = this.flags.iter_mut().find(|flag| flag.uid == flag_uid) {
                                    flag.level_uid = Some(uid);
                                }
                                cx.notify();
                            })
                            .ok();
                        },
                    );
                }
                menu
            });
            let weak = this.clone();
            let current_type = flag.log_type.clone();
            flag.type_menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
                for (value, label) in LOG_TYPES.iter().take(2) {
                    let weak = weak.clone();
                    menu = menu.toggleable_entry(*label, current_type == *value, IconPosition::Start, None, move |_, cx| {
                        weak.update(cx, |this, cx| {
                            if let Some(flag) = this.flags.iter_mut().find(|flag| flag.uid == flag_uid) {
                                flag.log_type = value.to_string();
                            }
                            cx.notify();
                        })
                        .ok();
                    });
                }
                menu
            });
        }
        cx.notify();
    }

    fn add_level(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_level(None, window, cx);
        self.selected_level = Some(self.levels.len() - 1);
        self.rebuild_menus(window, cx);
    }

    fn remove_level(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected_level.filter(|index| *index < self.levels.len()) else {
            return;
        };
        let level = self.levels.remove(index);
        if let Some(id) = level.id {
            self.deleted_levels.push(id);
        }
        for flag in &mut self.flags {
            if flag.level_uid == Some(level.uid) {
                flag.level_uid = None;
            }
        }
        self.selected_level = None;
        self.rebuild_menus(window, cx);
    }

    fn remove_flag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected_flag.filter(|index| *index < self.flags.len()) else {
            return;
        };
        self.drop_flag(index);
        self.selected_flag = None;
        self.rebuild_menus(window, cx);
    }

    fn drop_flag(&mut self, index: usize) {
        if let Some(id) = self.flags.remove(index).id {
            self.deleted_flags.push(id);
        }
    }

    fn delete_expired(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Utc::now();
        let expired: Vec<usize> = self
            .flags
            .iter()
            .enumerate()
            .filter(|(_, flag)| parse_local(&flag.expiration.read(cx).text(cx)).is_some_and(|time| time < now))
            .map(|(index, _)| index)
            .collect();
        for index in expired.into_iter().rev() {
            self.drop_flag(index);
        }
        self.selected_flag = None;
        self.rebuild_menus(window, cx);
    }

    fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = editor("", "Search users", window, cx);
        window.focus(&filter.focus_handle(cx), cx);
        let subscription = cx.subscribe_in(&filter, window, |_, _, event: &EditorEvent, _, cx| {
            if matches!(event, EditorEvent::Edited { .. }) {
                cx.notify();
            }
        });
        self.picker = Some(UserPicker { filter, _subscription: subscription });
        cx.notify();
    }

    fn pick_user(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        window.focus(&self.focus_handle, cx);
        let Some(user) = self.users.get(index).cloned() else {
            return;
        };
        let level_uid = self.levels.first().map(|level| level.uid);
        self.push_flag(None, Some(&user), level_uid, window, cx);
        self.selected_flag = Some(self.flags.len() - 1);
        self.rebuild_menus(window, cx);
    }

    fn plan(&mut self, cx: &mut Context<Self>) -> Option<Plan> {
        let now = Utc::now();
        let mut valid = true;
        let mut names: Vec<String> = Vec::new();
        let mut plan = Plan {
            delete_flags: self.deleted_flags.clone(),
            delete_levels: self.deleted_levels.clone(),
            known_levels: HashMap::default(),
            levels: Vec::new(),
            flags: Vec::new(),
        };
        for level in &mut self.levels {
            let name = level.name.read(cx).text(cx).trim().to_string();
            let levels = level.levels.read(cx).levels();
            level.error = if !valid_developer_name(&name) {
                Some("The name must start with a letter and use only letters, digits and single underscores".to_string())
            } else if names.contains(&name) {
                Some("Duplicate name".to_string())
            } else {
                None
            };
            names.push(name.clone());
            valid &= level.error.is_none();
            let unchanged = level.original.as_ref() == Some(&(name.clone(), levels));
            match (&level.id, unchanged) {
                (Some(id), true) => {
                    plan.known_levels.insert(level.uid, id.clone());
                }
                _ => plan.levels.push(LevelPlan { uid: level.uid, id: level.id.clone(), name, levels }),
            }
        }
        for flag in &mut self.flags {
            let text = flag.expiration.read(cx).text(cx);
            let unchanged = flag.original.as_ref() == Some(&(text.trim().to_string(), flag.level_uid));
            flag.error = None;
            if unchanged {
                continue;
            }
            let expiration = parse_local(&text);
            flag.error = match (expiration, flag.level_uid) {
                (None, _) => Some(format!("Expiration must look like {TIME_FORMAT}")),
                (_, None) => Some("Choose a debug level".to_string()),
                (Some(time), _) if time <= now => Some("Expiration must be in the future".to_string()),
                (Some(time), _) if time - flag.start.unwrap_or(now) > MAX_TRACE => {
                    Some("A trace flag lasts at most 24 hours".to_string())
                }
                _ => None,
            };
            valid &= flag.error.is_none();
            if let (Some(expiration), Some(level_uid), None) = (expiration, flag.level_uid, &flag.error) {
                plan.flags.push(FlagPlan {
                    uid: flag.uid,
                    id: flag.id.clone(),
                    entity_id: flag.entity_id.clone(),
                    log_type: flag.log_type.clone(),
                    expiration,
                    level_uid,
                });
            }
        }
        cx.notify();
        valid.then_some(plan)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(org), false) = (self.org.clone(), self.busy) else {
            return;
        };
        let Some(plan) = self.plan(cx) else {
            return;
        };
        self.busy = true;
        self.status = Some("Saving…".to_string());
        self.failed = false;
        let cwd = working_directory(&self.project, cx);
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = cx.background_spawn(apply(plan, org.username, cwd)).await;
            this.update_in(cx, |this, _, cx| {
                this.busy = false;
                this.task = None;
                this.finish_save(outcome, cx);
            })
            .log_err();
        }));
        cx.notify();
    }

    fn finish_save(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        let mut failed = !outcome.general.is_empty();
        for (uid, result) in outcome.levels {
            let current = self.levels.iter().find(|level| level.uid == uid).map(|level| {
                (level.name.read(cx).text(cx).trim().to_string(), level.levels.read(cx).levels())
            });
            let Some(level) = self.levels.iter_mut().find(|level| level.uid == uid) else {
                continue;
            };
            match result {
                Ok(id) => {
                    level.id = Some(id);
                    level.original = current;
                    level.error = None;
                }
                Err(error) => {
                    level.error = Some(error);
                    failed = true;
                }
            }
        }
        for (uid, result) in outcome.flags {
            let text = self
                .flags
                .iter()
                .find(|flag| flag.uid == uid)
                .map(|flag| flag.expiration.read(cx).text(cx).trim().to_string())
                .unwrap_or_default();
            let Some(flag) = self.flags.iter_mut().find(|flag| flag.uid == uid) else {
                continue;
            };
            match result {
                Ok(id) => {
                    flag.id = Some(id);
                    flag.original = Some((text, flag.level_uid));
                    flag.error = None;
                }
                Err(error) => {
                    flag.error = Some(error);
                    failed = true;
                }
            }
        }
        self.deleted_flags.clear();
        self.deleted_levels.clear();
        if failed {
            self.status = Some(outcome.general.first().cloned().unwrap_or_else(|| "Some rows could not be saved".to_string()));
            self.failed = true;
            cx.notify();
        } else {
            cx.emit(DismissEvent);
        }
    }

    fn section_header(title: &'static str, buttons: impl IntoElement, border: gpui::Hsla) -> impl IntoElement {
        h_flex()
            .justify_between()
            .items_center()
            .pb_1()
            .border_b_1()
            .border_color(border)
            .child(Label::new(title).weight(gpui::FontWeight::BOLD))
            .child(buttons)
    }

    fn render_levels(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let header = h_flex()
            .gap_1()
            .px_1()
            .child(heading("Name", NAME_WIDTH))
            .child(heading("Preset", crate::levels::PRESET_WIDTH))
            .children(
                crate::apex_soap::CATEGORIES
                    .iter()
                    .map(|(label, _)| heading(label, crate::levels::CELL_WIDTH)),
            );
        let rows = self.levels.iter().enumerate().map(|(index, level)| {
            v_flex()
                .id(("logging-level", level.uid))
                .px_1()
                .py_0p5()
                .when(self.selected_level == Some(index), |row| row.bg(colors.element_selected).rounded_sm())
                .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                    this.selected_level = Some(index);
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            div()
                                .w(px(NAME_WIDTH))
                                .flex_none()
                                .px_1()
                                .border_1()
                                .border_color(colors.border)
                                .rounded_sm()
                                .child(level.name.clone()),
                        )
                        .child(level.levels.clone()),
                )
                .children(level.error.clone().map(|error| Label::new(error).size(LabelSize::XSmall).color(Color::Error)))
        });
        let buttons = h_flex()
            .child(
                IconButton::new("logging-add-level", IconName::Plus)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Add debug level"))
                    .on_click(cx.listener(|this, _, window, cx| this.add_level(window, cx))),
            )
            .child(
                IconButton::new("logging-remove-level", IconName::Dash)
                    .icon_size(IconSize::Small)
                    .disabled(self.selected_level.is_none())
                    .tooltip(Tooltip::text("Remove debug level"))
                    .on_click(cx.listener(|this, _, window, cx| this.remove_level(window, cx))),
            );
        v_flex()
            .child(Self::section_header("Debug Levels", buttons, colors.border))
            .child(header)
            .child(
                div()
                    .id("logging-levels-scroll")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .child(v_flex().children(rows)),
            )
    }

    fn render_flags(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let error_color = cx.theme().status().error;
        let now = Utc::now();
        let header = h_flex()
            .gap_2()
            .px_1()
            .child(heading("Type", TYPE_WIDTH))
            .child(heading("Traced Entity", ENTITY_WIDTH))
            .child(heading("Created By", CREATED_BY_WIDTH))
            .child(heading("Start Date", DATE_WIDTH))
            .child(heading("Expiration Date", DATE_WIDTH))
            .child(heading("Debug Level", LEVEL_WIDTH));
        let rows = self.flags.iter().enumerate().map(|(index, flag)| {
            let username = self
                .users
                .iter()
                .find(|user| user.id == flag.entity_id)
                .map(|user| user.username.clone())
                .unwrap_or_default();
            let level_label = flag
                .level_uid
                .and_then(|uid| self.levels.iter().find(|level| level.uid == uid))
                .map(|level| level.name.read(cx).text(cx).trim().to_string())
                .unwrap_or_else(|| "<Select>".to_string());
            let type_cell = if flag.id.is_none() {
                DropdownMenu::new(
                    ("logging-flag-type", flag.uid),
                    log_type_label(&flag.log_type).to_string(),
                    flag.type_menu.clone(),
                )
                .style(DropdownStyle::Outlined)
                .trigger_size(ButtonSize::Compact)
                .into_any_element()
            } else {
                Label::new(log_type_label(&flag.log_type).to_string()).ml(px(CELL_INSET)).into_any_element()
            };
            let expired = parse_local(&flag.expiration.read(cx).text(cx)).is_some_and(|time| time < now);
            v_flex()
                .id(("logging-flag", flag.uid))
                .px_1()
                .py_0p5()
                .when(self.selected_flag == Some(index), |row| row.bg(colors.element_selected).rounded_sm())
                .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                    this.selected_flag = Some(index);
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(column(TYPE_WIDTH).child(type_cell))
                        .child(
                            column(ENTITY_WIDTH).pl(px(CELL_INSET)).child(
                                h_flex()
                                    .gap_2()
                                    .child(div().flex_none().max_w(px(150.)).child(Label::new(flag.entity_name.clone()).truncate()))
                                    .child(div().flex_1().min_w_0().child(Label::new(username).size(LabelSize::Small).color(Color::Muted).truncate())),
                            ),
                        )
                        .child(text_cell(CREATED_BY_WIDTH, flag.created_by.clone()))
                        .child(text_cell(DATE_WIDTH, flag.start.map(format_local).unwrap_or_default()))
                        .child(
                            column(DATE_WIDTH)
                                .px_1()
                                .border_1()
                                .border_color(if expired { error_color } else { colors.border })
                                .rounded_sm()
                                .child(flag.expiration.clone()),
                        )
                        .child(
                            column(LEVEL_WIDTH).child(
                                DropdownMenu::new(("logging-flag-level", flag.uid), level_label, flag.level_menu.clone())
                                    .style(DropdownStyle::Outlined)
                                    .trigger_size(ButtonSize::Compact),
                            ),
                        ),
                )
                .children(flag.error.clone().map(|error| Label::new(error).size(LabelSize::XSmall).color(Color::Error)))
        });
        let buttons = h_flex()
            .child(
                IconButton::new("logging-add-flag", IconName::Plus)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Add trace flag"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx))),
            )
            .child(
                IconButton::new("logging-remove-flag", IconName::Dash)
                    .icon_size(IconSize::Small)
                    .disabled(self.selected_flag.is_none())
                    .tooltip(Tooltip::text("Remove trace flag"))
                    .on_click(cx.listener(|this, _, window, cx| this.remove_flag(window, cx))),
            )
            .child(
                IconButton::new("logging-refresh", IconName::ArrowCircle)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Reload from the org"))
                    .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
            )
            .child(
                IconButton::new("logging-expired", IconName::Trash)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Delete expired trace flags"))
                    .on_click(cx.listener(|this, _, window, cx| this.delete_expired(window, cx))),
            );
        v_flex()
            .child(Self::section_header("Trace Flags", buttons, colors.border))
            .child(header)
            .child(
                div()
                    .id("logging-flags-scroll")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .child(v_flex().children(rows)),
            )
    }

    fn render_picker(&self, picker: &UserPicker, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors().clone();
        let needle = picker.filter.read(cx).text(cx).to_lowercase();
        let matches = self
            .users
            .iter()
            .enumerate()
            .filter(|(_, user)| {
                needle.is_empty()
                    || user.name.to_lowercase().contains(&needle)
                    || user.username.to_lowercase().contains(&needle)
            })
            .take(100)
            .map(|(index, user)| {
                h_flex()
                    .id(("logging-user", index))
                    .gap_2()
                    .px_2()
                    .py_0p5()
                    .hover(|row| row.bg(colors.element_hover))
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_user(index, window, cx)))
                    .child(Label::new(user.name.clone()))
                    .child(Label::new(user.username.clone()).size(LabelSize::Small).color(Color::Muted))
            });
        div().absolute().inset_0().occlude().flex().items_center().justify_center().child(
            v_flex()
                .elevation_3(cx)
                .w(px(520.))
                .h(px(420.))
                .p_2()
                .gap_1()
                .child(Label::new("Select a user").weight(gpui::FontWeight::BOLD))
                .child(div().px_1().border_1().border_color(colors.border).rounded_sm().child(picker.filter.clone()))
                .child(
                    div()
                        .id("logging-users-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(v_flex().children(matches)),
                ),
        )
    }
}

impl Render for LoggingModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status.clone().map(|text| {
            Label::new(text).size(LabelSize::Small).color(if self.failed { Color::Error } else { Color::Muted })
        });
        let picker = self.picker.as_ref().map(|picker| self.render_picker(picker, cx).into_any_element());
        v_flex()
            .key_context("SalesforceLogging")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| {
                if this.picker.take().is_some() {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                } else {
                    cx.emit(DismissEvent);
                }
            }))
            .elevation_3(cx)
            .relative()
            .w(px(1360.))
            .min_h(px(420.))
            .max_w(relative(0.95))
            .max_h(relative(0.9))
            .p_3()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_baseline()
                    .child(Headline::new(self.title()).size(HeadlineSize::Small))
                    .children(status),
            )
            .child(self.render_levels(cx))
            .child(self.render_flags(cx))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("logging-cancel", "Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))))
                    .child(
                        Button::new("logging-save", "Save")
                            .style(ButtonStyle::Tinted(ui::TintColor::Accent))
                            .disabled(self.busy || self.org.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
            .children(picker)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn developer_names() {
        assert!(valid_developer_name("Zed_FSL_Playground"));
        assert!(!valid_developer_name("1abc"));
        assert!(!valid_developer_name("a__b"));
        assert!(!valid_developer_name("a_"));
        assert!(!valid_developer_name("has space"));
    }

    #[test]
    fn local_time_round_trips_to_the_minute() {
        let time = parse_local("2026-11-03 14:30").unwrap();
        assert_eq!(format_local(time), "2026-11-03 14:30");
        assert!(parse_local("tomorrow").is_none());
    }
}
