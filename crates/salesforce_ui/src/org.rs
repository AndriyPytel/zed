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
}

pub struct OrgBroadcaster;

impl EventEmitter<OrgBroadcast> for OrgBroadcaster {}

struct GlobalBroadcaster(Entity<OrgBroadcaster>);

impl Global for GlobalBroadcaster {}

pub fn org_broadcast(cx: &mut App) -> Entity<OrgBroadcaster> {
    if let Some(global) = cx.try_global::<GlobalBroadcaster>() {
        return global.0.clone();
    }
    let entity = cx.new(|_| OrgBroadcaster);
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
}
