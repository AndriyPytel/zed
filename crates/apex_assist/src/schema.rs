use anyhow::{Context as _, Result, anyhow};
use collections::HashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use util::command::{Stdio, new_command};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub relationship: Option<String>,
    pub reference_to: Vec<String>,
    pub filterable: bool,
    pub picklist: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Describe {
    pub name: String,
    pub fields: Vec<Field>,
    pub children: Vec<(String, String)>,
}

impl Describe {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name.eq_ignore_ascii_case(name))
    }

    pub fn relationship(&self, name: &str) -> Option<&Field> {
        self.fields
            .iter()
            .find(|f| f.relationship.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(name)))
    }

    pub fn child(&self, relationship: &str) -> Option<&str> {
        self.children
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(relationship))
            .map(|(_, object)| object.as_str())
    }
}

pub fn parse_describe(result: &Value) -> Describe {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    Describe {
        name: text(&result["name"]),
        fields: result["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| Field {
                name: text(&f["name"]),
                label: text(&f["label"]),
                kind: text(&f["type"]),
                relationship: f["relationshipName"].as_str().map(str::to_string),
                reference_to: f["referenceTo"].as_array().into_iter().flatten().map(text).collect(),
                filterable: f["filterable"].as_bool().unwrap_or(true),
                picklist: f["picklistValues"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["active"].as_bool().unwrap_or(true))
                    .map(|p| text(&p["value"]))
                    .collect(),
            })
            .collect(),
        children: result["childRelationships"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| Some((c["relationshipName"].as_str()?.to_string(), text(&c["childSObject"]))))
            .collect(),
    }
}

#[derive(Default)]
struct State {
    orgs: HashMap<PathBuf, String>,
    describes: HashMap<(String, String), Arc<Describe>>,
    objects: HashMap<String, Arc<Vec<String>>>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

fn root() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state/zed-salesforce/describe")
}

fn org_dir(org: &str) -> PathBuf {
    root().join(org)
}

pub fn refresh() {
    *STATE.lock().unwrap() = State::default();
    std::fs::remove_dir_all(root()).ok();
}

async fn run_sf(args: &[&str], cwd: &Path) -> Result<Value> {
    let home = std::env::var("HOME").unwrap_or_default();
    let path = format!(
        "{home}/.local/bin:/opt/homebrew/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );
    let output = new_command("sf")
        .args(args)
        .arg("--json")
        .env("PATH", path)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .await
        .context("failed to start sf")?;
    let mut envelope: Value = serde_json::from_slice(&output.stdout).context("sf returned no JSON")?;
    if envelope["status"].as_i64().unwrap_or(1) != 0 {
        return Err(anyhow!("{}", envelope["message"].as_str().unwrap_or("sf failed")));
    }
    Ok(envelope["result"].take())
}

pub async fn target_org(cwd: &Path) -> Result<String> {
    if let Some(org) = STATE.lock().unwrap().orgs.get(cwd) {
        return Ok(org.clone());
    }
    let result = run_sf(&["config", "get", "target-org"], cwd).await?;
    let org = result
        .get(0)
        .and_then(|entry| entry["value"].as_str())
        .ok_or_else(|| anyhow!("no target-org"))?
        .to_string();
    STATE.lock().unwrap().orgs.insert(cwd.to_path_buf(), org.clone());
    Ok(org)
}

pub async fn describe(org: &str, object: &str, cwd: &Path) -> Result<Arc<Describe>> {
    let key = (org.to_string(), object.to_ascii_lowercase());
    if let Some(found) = STATE.lock().unwrap().describes.get(&key) {
        return Ok(found.clone());
    }
    let file = org_dir(org).join(format!("{object}.json"));
    let loaded = match std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Describe>(&b).ok()) {
        Some(describe) => describe,
        None => {
            let result = run_sf(&["sobject", "describe", "--sobject", object, "--target-org", org], cwd).await?;
            let describe = parse_describe(&result);
            std::fs::create_dir_all(org_dir(org)).ok();
            std::fs::write(&file, serde_json::to_vec(&describe)?).ok();
            describe
        }
    };
    let describe = Arc::new(loaded);
    STATE.lock().unwrap().describes.insert(key, describe.clone());
    Ok(describe)
}

pub async fn objects(org: &str, cwd: &Path) -> Result<Arc<Vec<String>>> {
    if let Some(found) = STATE.lock().unwrap().objects.get(org) {
        return Ok(found.clone());
    }
    let file = org_dir(org).join("_objects.json");
    let names = match std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok()) {
        Some(names) => names,
        None => {
            let result = run_sf(&["sobject", "list", "--sobject", "all", "--target-org", org], cwd).await?;
            let names: Vec<String> = result
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| n.as_str().map(str::to_string))
                .collect();
            std::fs::create_dir_all(org_dir(org)).ok();
            std::fs::write(&file, serde_json::to_vec(&names)?).ok();
            names
        }
    };
    let names = Arc::new(names);
    STATE.lock().unwrap().objects.insert(org.to_string(), names.clone());
    Ok(names)
}

/// Follows relationship names from `object`; the first `referenceTo` wins for polymorphic fields.
pub async fn resolve_path(org: &str, object: &str, path: &[String], cwd: &Path) -> Result<Arc<Describe>> {
    let mut current = describe(org, object, cwd).await?;
    for segment in path {
        let target = current
            .relationship(segment)
            .and_then(|f| f.reference_to.first().cloned())
            .ok_or_else(|| anyhow!("unknown relationship {segment}"))?;
        current = describe(org, &target, cwd).await?;
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn describe_keeps_what_completion_needs() {
        let parsed = parse_describe(&json!({
            "name": "Account",
            "fields": [
                {"name": "OwnerId", "label": "Owner ID", "type": "reference", "relationshipName": "Owner",
                 "referenceTo": ["User"], "filterable": true, "picklistValues": []},
                {"name": "Type", "label": "Type", "type": "picklist", "relationshipName": null,
                 "referenceTo": [], "filterable": true,
                 "picklistValues": [{"value": "Prospect", "active": true}, {"value": "Old", "active": false}]}
            ],
            "childRelationships": [{"relationshipName": "Contacts", "childSObject": "Contact"},
                                   {"relationshipName": null, "childSObject": "Hidden"}]
        }));
        assert_eq!(parsed.relationship("owner").unwrap().reference_to, vec!["User"]);
        assert_eq!(parsed.field("type").unwrap().picklist, vec!["Prospect"]);
        assert_eq!(parsed.child("contacts"), Some("Contact"));
        assert_eq!(parsed.children.len(), 1);
    }
}
