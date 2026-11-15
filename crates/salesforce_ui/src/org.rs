use crate::sf::run_sf;
use anyhow::Result;
use gpui::{App, AppContext, Entity, EventEmitter, Global};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct Org {
    pub alias: Option<String>,
    pub username: String,
    pub instance_url: Option<String>,
}

impl Org {
    pub fn display_name(&self) -> String {
        self.alias.clone().unwrap_or_else(|| self.username.clone())
    }

    pub fn label(&self) -> String {
        match &self.alias {
            Some(alias) => format!("DX {alias} ({})", self.username),
            None => format!("DX {}", self.username),
        }
    }
}

pub enum OrgBroadcast {
    DefaultChanged(String),
    LogsChanged(String),
    ActivityStarted(usize, String),
    ActivityFinished(usize),
}

#[derive(Default)]
pub struct OrgBroadcaster {
    next_activity: usize,
}

#[derive(Default)]
pub struct Activities {
    running: Vec<(usize, String)>,
}

impl Activities {
    pub fn apply(&mut self, event: &OrgBroadcast) {
        match event {
            OrgBroadcast::ActivityStarted(id, label) => self.running.push((*id, label.clone())),
            OrgBroadcast::ActivityFinished(id) => self.running.retain(|(running, _)| running != id),
            OrgBroadcast::DefaultChanged(_) | OrgBroadcast::LogsChanged(_) => {}
        }
    }

    pub fn label(&self) -> Option<String> {
        let (_, latest) = self.running.last()?;
        Some(match self.running.len() - 1 {
            0 => latest.clone(),
            others => format!("{latest} (+{others})"),
        })
    }
}

pub fn start_activity(label: String, cx: &mut App) -> usize {
    org_broadcast(cx).update(cx, |broadcaster, cx| {
        let id = broadcaster.next_activity;
        broadcaster.next_activity += 1;
        cx.emit(OrgBroadcast::ActivityStarted(id, label));
        id
    })
}

pub fn finish_activity(id: usize, cx: &mut App) {
    org_broadcast(cx).update(cx, |_, cx| cx.emit(OrgBroadcast::ActivityFinished(id)));
}

impl EventEmitter<OrgBroadcast> for OrgBroadcaster {}

struct GlobalBroadcaster(Entity<OrgBroadcaster>);

impl Global for GlobalBroadcaster {}

pub fn org_broadcast(cx: &mut App) -> Entity<OrgBroadcaster> {
    if let Some(global) = cx.try_global::<GlobalBroadcaster>() {
        return global.0.clone();
    }
    let entity = cx.new(|_| OrgBroadcaster::default());
    cx.set_global(GlobalBroadcaster(entity.clone()));
    entity
}

pub struct OrgList {
    pub orgs: Vec<Org>,
    pub default: Option<usize>,
}

pub async fn load_orgs(cwd: &Path) -> Result<OrgList> {
    let listed = run_sf(&["org", "list", "--skip-connection-status"], cwd).await?;
    let configured = run_sf(&["config", "get", "target-org"], cwd).await.ok();
    let target = configured
        .as_ref()
        .and_then(|value| value.get(0))
        .and_then(|entry| entry["value"].as_str())
        .map(str::to_string);
    Ok(build_org_list(&listed, target.as_deref()))
}

pub fn build_org_list(listed: &Value, target: Option<&str>) -> OrgList {
    let mut orgs: Vec<Org> = Vec::new();
    if let Some(groups) = listed.as_object() {
        for group in groups.values().filter_map(Value::as_array) {
            for entry in group {
                let Some(username) = entry["username"].as_str() else {
                    continue;
                };
                if orgs.iter().any(|org| org.username == username) {
                    continue;
                }
                orgs.push(Org {
                    alias: entry["alias"].as_str().map(str::to_string),
                    username: username.to_string(),
                    instance_url: entry["instanceUrl"].as_str().map(str::to_string),
                });
            }
        }
    }
    let default = target.and_then(|target| {
        orgs.iter()
            .position(|org| org.username == target || org.alias.as_deref() == Some(target))
    });
    OrgList { orgs, default }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dedupes_and_resolves_default_by_alias() {
        let listed = json!({
            "nonScratchOrgs": [{"alias": "dev", "username": "a@x.com", "instanceUrl": "https://x.my.salesforce.com"}],
            "devHubs": [{"alias": "dev", "username": "a@x.com"}],
            "sandboxes": [{"username": "b@x.com"}]
        });
        let list = build_org_list(&listed, Some("dev"));
        assert_eq!(list.orgs.len(), 2);
        assert_eq!(list.default, Some(0));
        assert_eq!(list.orgs[0].label(), "DX dev (a@x.com)");
        assert_eq!(list.orgs[0].instance_url.as_deref(), Some("https://x.my.salesforce.com"));
        assert_eq!(list.orgs[1].instance_url, None);
        assert_eq!(build_org_list(&listed, None).default, None);
    }

    #[test]
    fn nothing_running_shows_no_label() {
        assert_eq!(Activities::default().label(), None);
    }

    #[test]
    fn a_running_action_shows_its_label_until_it_finishes() {
        let mut activities = Activities::default();
        activities.apply(&OrgBroadcast::ActivityStarted(0, "Deploying Foo".into()));
        assert_eq!(activities.label().as_deref(), Some("Deploying Foo"));
        activities.apply(&OrgBroadcast::ActivityFinished(0));
        assert_eq!(activities.label(), None);
    }

    #[test]
    fn with_several_actions_the_latest_label_and_the_extra_count_show_until_the_last_one_ends() {
        let mut activities = Activities::default();
        activities.apply(&OrgBroadcast::ActivityStarted(0, "Deploying Foo".into()));
        activities.apply(&OrgBroadcast::ActivityStarted(1, "Comparing Bar.cls".into()));
        assert_eq!(activities.label().as_deref(), Some("Comparing Bar.cls (+1)"));
        activities.apply(&OrgBroadcast::ActivityFinished(1));
        assert_eq!(activities.label().as_deref(), Some("Deploying Foo"));
        activities.apply(&OrgBroadcast::ActivityFinished(0));
        assert_eq!(activities.label(), None);
    }

    #[test]
    fn finishing_an_unknown_action_changes_nothing() {
        let mut activities = Activities::default();
        activities.apply(&OrgBroadcast::ActivityStarted(0, "Deploying Foo".into()));
        activities.apply(&OrgBroadcast::ActivityFinished(7));
        assert_eq!(activities.label().as_deref(), Some("Deploying Foo"));
    }

    #[gpui::test]
    fn started_and_finished_actions_reach_subscribers_with_distinct_ids(cx: &mut gpui::TestAppContext) {
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Activities::default()));
        cx.update(|cx| {
            let seen = seen.clone();
            let broadcaster = org_broadcast(cx);
            cx.subscribe(&broadcaster, move |_, event: &OrgBroadcast, _| seen.borrow_mut().apply(event)).detach();
        });
        let first = cx.update(|cx| start_activity("Deploying Foo".into(), cx));
        let second = cx.update(|cx| start_activity("Comparing Bar.cls".into(), cx));
        assert_ne!(first, second);
        assert_eq!(seen.borrow().label().as_deref(), Some("Comparing Bar.cls (+1)"));
        cx.update(|cx| finish_activity(first, cx));
        cx.update(|cx| finish_activity(second, cx));
        assert_eq!(seen.borrow().label(), None);
    }
}
