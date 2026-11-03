use crate::scope::Key;
use crate::sf::run_sf;
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use util::command::{Stdio, new_command};

const COMMON_TYPES: &[&str] = &[
    "ApexClass",
    "ApexTrigger",
    "ApexPage",
    "ApexComponent",
    "AuraDefinitionBundle",
    "LightningComponentBundle",
    "CustomObject",
    "CustomField",
    "CustomLabels",
    "CustomTab",
    "CustomApplication",
    "FlexiPage",
    "Flow",
    "Layout",
    "PermissionSet",
    "Profile",
    "StaticResource",
    "GlobalValueSet",
    "QuickAction",
    "RemoteSiteSetting",
];

const LISTING_BATCH: usize = 6;

/// The default package directory comes first.
pub fn parse_package_dirs(project_json: &str) -> Vec<String> {
    let parsed: Value = serde_json::from_str(project_json).unwrap_or(Value::Null);
    let mut dirs: Vec<(bool, String)> = parsed["packageDirectories"]
        .as_array()
        .map(|dirs| {
            dirs.iter()
                .filter_map(|dir| {
                    let path = dir["path"].as_str()?.to_string();
                    Some((dir["default"].as_bool().unwrap_or(false), path))
                })
                .collect()
        })
        .unwrap_or_default();
    dirs.sort_by_key(|(is_default, _)| !is_default);
    dirs.into_iter().map(|(_, path)| path).collect()
}

pub fn package_dirs(root: &Path) -> Result<Vec<String>> {
    let text = std::fs::read_to_string(root.join("sfdx-project.json"))
        .map_err(|error| anyhow!("no sfdx-project.json in {}: {error}", root.display()))?;
    Ok(parse_package_dirs(&text))
}

pub fn parse_manifest(xml: &str) -> Vec<Key> {
    let mut keys = BTreeSet::new();
    for block in xml.split("<types>").skip(1) {
        let block = block.split("</types>").next().unwrap_or("");
        let Some(type_name) = between(block, "<name>", "</name>") else {
            continue;
        };
        for member in block.split("<members>").skip(1) {
            if let Some(name) = member.split("</members>").next() {
                keys.insert((type_name.to_string(), name.to_string()));
            }
        }
    }
    keys.into_iter().collect()
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let end = text[start..].find(close)? + start;
    Some(&text[start..end])
}

/// Server entries owned by installed managed packages are dropped: they cannot be retrieved or deployed.
/// A type with one result may come back as an object and an empty type as null.
pub fn parse_listing(listing: &Value) -> Vec<Key> {
    let entries: Vec<&Value> = match listing {
        Value::Array(entries) => entries.iter().collect(),
        Value::Object(_) => vec![listing],
        _ => Vec::new(),
    };
    let mut keys = BTreeSet::new();
    for entry in entries {
        if entry["manageableState"].as_str() == Some("installed") {
            continue;
        }
        if let (Some(type_name), Some(name)) = (entry["type"].as_str(), entry["fullName"].as_str()) {
            keys.insert((type_name.to_string(), name.to_string()));
        }
    }
    keys.into_iter().collect()
}

pub fn parse_type_names(described: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    if let Some(objects) = described["metadataObjects"].as_array() {
        for object in objects {
            if let Some(name) = object["xmlName"].as_str() {
                names.insert(name.to_string());
            }
            if let Some(children) = object["childXmlNames"].as_array() {
                names.extend(children.iter().filter_map(|child| child.as_str().map(str::to_string)));
            }
        }
    }
    names
}

pub fn listing_types(local: &[Key], known: &BTreeSet<String>) -> Vec<String> {
    let mut types: BTreeSet<String> = local.iter().map(|key| key.0.clone()).collect();
    types.extend(
        COMMON_TYPES
            .iter()
            .filter(|name| known.contains(**name))
            .map(|name| name.to_string()),
    );
    types.into_iter().collect()
}

static MANIFEST_RUNS: AtomicUsize = AtomicUsize::new(0);

pub async fn components_for_paths(root: &Path, paths: &[PathBuf]) -> Result<Vec<Key>> {
    let output_dir = std::env::temp_dir().join(format!(
        "zed-sf-manifest-{}-{}",
        std::process::id(),
        MANIFEST_RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    let output_dir_arg = output_dir.to_string_lossy().into_owned();
    let path_args: Vec<String> = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
    let mut args = vec!["project", "generate", "manifest", "--output-dir", &output_dir_arg];
    for path in &path_args {
        args.push("--source-dir");
        args.push(path);
    }
    let result = run_sf(&args, root).await?;
    let manifest_path = result["path"].as_str().ok_or_else(|| anyhow!("sf wrote no manifest"))?;
    let xml = std::fs::read_to_string(manifest_path)?;
    std::fs::remove_dir_all(&output_dir).ok();
    Ok(parse_manifest(&xml))
}

pub async fn local_components(root: &Path, dirs: &[String]) -> Result<Vec<Key>> {
    let paths: Vec<PathBuf> = dirs.iter().map(|dir| root.join(dir)).collect();
    components_for_paths(root, &paths).await
}

pub fn parse_changed_files(porcelain: &str, top_level: &Path) -> Vec<PathBuf> {
    porcelain
        .lines()
        .filter(|line| line.len() > 3 && !line[..2].contains('D'))
        .map(|line| {
            let path = line[3..].rsplit(" -> ").next().unwrap_or("").trim_matches('"');
            top_level.join(path)
        })
        .filter(|path| path.exists())
        .collect()
}

async fn git_output(root: &Path, args: &[&str]) -> Result<String> {
    let output = new_command("git")
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| anyhow!("failed to start git: {error}"))?;
    if !output.status.success() {
        return Err(anyhow!("{}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub async fn modified_components(root: &Path, dirs: &[String]) -> Result<Vec<Key>> {
    let top_level = git_output(root, &["rev-parse", "--show-toplevel"]).await?;
    let mut args = vec!["status", "--porcelain", "--untracked-files=all", "--"];
    args.extend(dirs.iter().map(String::as_str));
    let porcelain = git_output(root, &args).await?;
    let files: Vec<PathBuf> = parse_changed_files(&porcelain, Path::new(top_level.trim()))
        .into_iter()
        .filter(|path| dirs.iter().any(|dir| path.starts_with(root.join(dir))))
        .collect();
    if files.is_empty() {
        return Ok(Vec::new());
    }
    components_for_paths(root, &files).await
}

pub fn parse_changed_names(names: &str, top_level: &Path) -> Vec<PathBuf> {
    names
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| top_level.join(name.trim_matches('"')))
        .filter(|path| path.exists())
        .collect()
}

/// Files that differ between `since` and the working tree (tracked diff plus untracked), mapped to components like [`modified_components`].
pub async fn changed_since(root: &Path, dirs: &[String], since: &str) -> Result<Vec<Key>> {
    let top_level = git_output(root, &["rev-parse", "--show-toplevel"]).await?;
    let top_level = PathBuf::from(top_level.trim());
    let mut diff = vec!["diff", "--name-only", since, "--"];
    diff.extend(dirs.iter().map(String::as_str));
    let mut untracked = vec!["ls-files", "--others", "--exclude-standard", "--"];
    untracked.extend(dirs.iter().map(String::as_str));
    let names = format!("{}\n{}", git_output(root, &diff).await?, git_output(root, &untracked).await?);
    let files: Vec<PathBuf> = parse_changed_names(&names, &top_level)
        .into_iter()
        .filter(|path| dirs.iter().any(|dir| path.starts_with(root.join(dir))))
        .collect();
    if files.is_empty() {
        return Ok(Vec::new());
    }
    components_for_paths(root, &files).await
}

pub async fn server_components(
    username: &str,
    root: &Path,
    local: &[Key],
) -> Result<Vec<Key>> {
    let described = run_sf(&["org", "list", "metadata-types", "--target-org", username], root).await?;
    let types = listing_types(local, &parse_type_names(&described));
    let mut keys = BTreeSet::new();
    for batch in types.chunks(LISTING_BATCH) {
        let listings = futures::future::join_all(batch.iter().map(|type_name| async move {
            let args = ["org", "list", "metadata", "--metadata-type", type_name.as_str(), "--target-org", username];
            run_sf(&args, root).await
        }))
        .await;
        for listing in listings.into_iter().flatten() {
            keys.extend(parse_listing(&listing));
        }
    }
    Ok(keys.into_iter().collect())
}

#[derive(Serialize, Deserialize)]
pub struct Cache {
    pub fetched_at: u64,
    pub components: Vec<Key>,
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn cache_path(state_dir: &Path, username: &str) -> PathBuf {
    let safe: String = username
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '@' | '-') { c } else { '_' })
        .collect();
    state_dir.join(format!("{safe}.json"))
}

pub fn state_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".local/state/zed-salesforce")
}

pub fn load_cache(state_dir: &Path, username: &str) -> Option<Cache> {
    let text = std::fs::read_to_string(cache_path(state_dir, username)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn save_cache(state_dir: &Path, username: &str, cache: &Cache) -> Result<()> {
    std::fs::create_dir_all(state_dir)?;
    std::fs::write(cache_path(state_dir, username), serde_json::to_string(cache)?)?;
    Ok(())
}

pub fn age_label(now: u64, fetched_at: u64) -> String {
    let seconds = now.saturating_sub(fetched_at);
    match seconds {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
        let mut envelope: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        envelope["result"].take()
    }

    #[test]
    fn changed_names_skip_deleted_files() {
        let dir = std::env::temp_dir().join(format!("zed-sf-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.cls"), "").unwrap();
        let found = parse_changed_names("a.cls\ngone.cls\n\n", &dir);
        assert_eq!(found, vec![dir.join("a.cls")]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn manifest_lists_type_and_name() {
        let xml = "<Package><types><members>A</members><members>B</members><name>ApexClass</name></types>\
                   <types><members>c</members><name>LightningComponentBundle</name></types><version>62.0</version></Package>";
        let keys = parse_manifest(xml);
        assert_eq!(keys.len(), 3);
        assert!(keys.contains(&("LightningComponentBundle".into(), "c".into())));
    }

    #[test]
    fn listing_array_object_and_null() {
        let mut listing = fixture("list_apexclass.json");
        assert!(parse_listing(&listing).is_empty());
        for entry in listing.as_array_mut().unwrap() {
            entry["manageableState"] = "unmanaged".into();
        }
        let array = parse_listing(&listing);
        assert_eq!(array.len(), 3);
        assert!(array.iter().all(|key| key.0 == "ApexClass"));
        let mut single = fixture("list_flow.json");
        single[0]["manageableState"] = "unmanaged".into();
        assert_eq!(parse_listing(&single).len(), 1);
        assert_eq!(parse_listing(&single[0]).len(), 1);
        assert!(parse_listing(&Value::Null).is_empty());
        assert!(parse_listing(&serde_json::json!([])).is_empty());
    }

    #[test]
    fn installed_package_entries_are_dropped() {
        let listing = serde_json::json!([
            {"type": "ApexClass", "fullName": "a", "manageableState": "installed"},
            {"type": "ApexClass", "fullName": "b", "manageableState": "unmanaged"}
        ]);
        assert_eq!(parse_listing(&listing), [("ApexClass".to_string(), "b".to_string())]);
    }

    #[test]
    fn types_include_children_and_local() {
        let known = parse_type_names(&fixture("metadata_types.json"));
        assert!(known.contains("ApexClass"));
        assert!(known.contains("CustomLabel"));
        let types = listing_types(&[("Odd".into(), "x".into())], &known);
        assert!(types.contains(&"Odd".to_string()));
        assert!(types.contains(&"ApexClass".to_string()));
    }

    #[test]
    fn package_dirs_from_project_json() {
        let json = r#"{"packageDirectories":[{"path":"other"},{"path":"force-app","default":true}]}"#;
        assert_eq!(parse_package_dirs(json), ["force-app", "other"]);
        assert!(parse_package_dirs("not json").is_empty());
    }

    #[test]
    fn changed_files_skip_deleted_and_follow_renames() {
        let dir = std::env::temp_dir().join(format!("zed-sf-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.cls"), "").unwrap();
        std::fs::write(dir.join("b.cls"), "").unwrap();
        let porcelain = " M a.cls\n D gone.cls\nR  old.cls -> b.cls\n?? missing.cls\n";
        let files = parse_changed_files(porcelain, &dir);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(files, [dir.join("a.cls"), dir.join("b.cls")]);
    }

    #[test]
    fn cache_round_trip_and_age() {
        let dir = std::env::temp_dir().join(format!("zed-sf-cache-{}", std::process::id()));
        let cache = Cache { fetched_at: 100, components: vec![("A".into(), "b".into())] };
        save_cache(&dir, "me@x.com", &cache).unwrap();
        let loaded = load_cache(&dir, "me@x.com").unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(loaded.components, cache.components);
        assert!(load_cache(&dir, "other").is_none());
        assert_eq!(age_label(100 + 125, 100), "2 min ago");
        assert_eq!(age_label(100 + 7300, 100), "2 h ago");
    }
}
