use crate::scope::Key;
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: u32 = 1;
pub const HISTORY_CAP: usize = 200;
pub const OUTPUT_CAP: usize = 8000;
pub const AD_HOC: &str = "(ad hoc)";
pub const DEPLOY_ON_SAVE: &str = "Deploy on save";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub ignore_errors: bool,
    pub ignore_warnings: bool,
    pub check_only: bool,
    pub test_level: Option<String>,
    pub tests: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    #[default]
    Fixed,
    GitDiff { since: String },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Definition {
    pub name: String,
    pub org: String,
    pub components: Vec<String>,
    pub options: Options,
    pub source: Source,
    pub note: Option<String>,
}

impl Definition {
    pub fn keys(&self) -> Vec<Key> {
        self.components.iter().filter_map(|text| parse_key(text)).collect()
    }

    pub fn tests_label(&self) -> String {
        match (&self.options.test_level, self.options.tests.len()) {
            (Some(level), 0) => level.clone(),
            (Some(_), count) => format!("{count} specified"),
            (None, _) => "Default".to_string(),
        }
    }
}

pub fn parse_key(text: &str) -> Option<Key> {
    let (kind, name) = text.split_once(':')?;
    (!kind.is_empty() && !name.is_empty()).then(|| (kind.to_string(), name.to_string()))
}

pub fn key_text(key: &Key) -> String {
    format!("{}:{}", key.0, key.1)
}

pub fn split_tests(text: &str) -> Vec<String> {
    text.split([',', '\n'])
        .map(str::trim)
        .filter(|test| !test.is_empty())
        .map(str::to_string)
        .collect()
}

#[derive(Serialize, Deserialize)]
struct DefinitionFile {
    version: u32,
    deployments: Vec<Definition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryEntry {
    pub definition: String,
    pub org: String,
    pub started: u64,
    pub finished: u64,
    pub succeeded: bool,
    pub check_only: bool,
    pub deploy_id: Option<String>,
    pub components: u32,
    pub tests: u32,
    pub failures: String,
    pub output: String,
}

impl HistoryEntry {
    pub fn can_quick_deploy(&self) -> bool {
        self.succeeded && self.check_only && self.deploy_id.is_some()
    }

    pub fn duration_secs(&self) -> u64 {
        self.finished.saturating_sub(self.started)
    }
}

#[derive(Serialize, Deserialize)]
struct HistoryFile {
    version: u32,
    runs: Vec<HistoryEntry>,
}

pub fn definitions_path(root: &Path) -> PathBuf {
    root.join(".zed/salesforce-deployments.json")
}

pub fn history_path(root: &Path) -> PathBuf {
    root.join(".zed/salesforce-deployments-history.json")
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

pub fn load_definitions(root: &Path) -> Result<Vec<Definition>> {
    let path = definitions_path(root);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(Vec::new());
    };
    let file: DefinitionFile = serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
    if file.version > SCHEMA_VERSION {
        bail!("{} has schema version {}, this build reads {}", path.display(), file.version, SCHEMA_VERSION);
    }
    Ok(file.deployments)
}

pub fn save_definitions(root: &Path, definitions: &[Definition]) -> Result<()> {
    let mut sorted = definitions.to_vec();
    sorted.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
    write_json(&definitions_path(root), &DefinitionFile { version: SCHEMA_VERSION, deployments: sorted })
}

pub fn exists(definitions: &[Definition], name: &str) -> bool {
    definitions.iter().any(|definition| definition.name == name)
}

pub fn upsert(definitions: &mut Vec<Definition>, definition: Definition) {
    match definitions.iter_mut().find(|existing| existing.name == definition.name) {
        Some(existing) => *existing = definition,
        None => definitions.push(definition),
    }
}

pub fn copy_name(definitions: &[Definition], name: &str) -> String {
    let first = format!("{name} copy");
    if !exists(definitions, &first) {
        return first;
    }
    (2..)
        .map(|number| format!("{name} copy {number}"))
        .find(|candidate| !exists(definitions, candidate))
        .unwrap_or(first)
}

pub fn load_history(root: &Path) -> Vec<HistoryEntry> {
    std::fs::read_to_string(history_path(root))
        .ok()
        .and_then(|text| serde_json::from_str::<HistoryFile>(&text).ok())
        .map(|file| file.runs)
        .unwrap_or_default()
}

pub fn append_history(root: &Path, mut entry: HistoryEntry) -> Result<()> {
    if entry.output.len() > OUTPUT_CAP {
        let mut end = OUTPUT_CAP;
        while !entry.output.is_char_boundary(end) {
            end -= 1;
        }
        entry.output.truncate(end);
    }
    let mut runs = load_history(root);
    runs.push(entry);
    if runs.len() > HISTORY_CAP {
        runs.drain(..runs.len() - HISTORY_CAP);
    }
    write_json(&history_path(root), &HistoryFile { version: SCHEMA_VERSION, runs })
}

pub fn last_run<'a>(history: &'a [HistoryEntry], name: &str) -> Option<&'a HistoryEntry> {
    history.iter().rev().find(|entry| entry.definition == name)
}

/// `YYYY-MM-DD HH:MM` in UTC.
pub fn format_time(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let minutes = secs % 86400 / 60;
    let shifted = days + 719468;
    let era = shifted.div_euclid(146097);
    let day_of_era = shifted.rem_euclid(146097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}", minutes / 60, minutes % 60)
}

pub fn format_duration(secs: u64) -> String {
    if secs < 60 { format!("{secs}s") } else { format!("{}m {:02}s", secs / 60, secs % 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(name: &str) -> Definition {
        Definition {
            name: name.into(),
            org: "FSL_Playground".into(),
            components: vec!["ApexClass:A".into(), "Layout:Account-My Layout".into()],
            options: Options {
                check_only: true,
                test_level: Some("RunSpecifiedTests".into()),
                tests: vec!["ATest".into()],
                ..Default::default()
            },
            source: Source::GitDiff { since: "main".into() },
            note: Some("tell QA".into()),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zed-sf-deployments-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        dir
    }

    #[test]
    fn definitions_round_trip_sorted_by_name() {
        let root = scratch("defs");
        save_definitions(&root, &[definition("b release"), definition("A hotfix")]).unwrap();
        let loaded = load_definitions(&root).unwrap();
        assert_eq!(loaded.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["A hotfix", "b release"]);
        assert_eq!(loaded[0], definition("A hotfix"));
        let text = std::fs::read_to_string(definitions_path(&root)).unwrap();
        assert!(text.starts_with("{\n  \"version\": 1,"));
        assert!(text.contains("\"type\": \"git_diff\""));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn missing_file_is_empty_and_newer_schema_is_refused() {
        let root = scratch("schema");
        assert!(load_definitions(&root).unwrap().is_empty());
        std::fs::create_dir_all(root.join(".zed")).unwrap();
        std::fs::write(definitions_path(&root), r#"{"version": 9, "deployments": []}"#).unwrap();
        assert!(load_definitions(&root).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn upsert_overwrites_by_name_and_copy_names_are_unique() {
        let mut all = vec![definition("x")];
        let mut changed = definition("x");
        changed.org = "other".into();
        upsert(&mut all, changed);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].org, "other");
        all.push(definition("x copy"));
        assert_eq!(copy_name(&all, "x"), "x copy 2");
    }

    #[test]
    fn history_is_capped_and_truncates_output() {
        let root = scratch("history");
        for index in 0..(HISTORY_CAP + 5) {
            let entry = HistoryEntry { definition: "d".into(), started: index as u64, output: "é".repeat(OUTPUT_CAP), ..Default::default() };
            append_history(&root, entry).unwrap();
        }
        let runs = load_history(&root);
        assert_eq!(runs.len(), HISTORY_CAP);
        assert_eq!(runs[0].started, 5);
        assert!(runs[0].output.len() <= OUTPUT_CAP);
        assert_eq!(last_run(&runs, "d").unwrap().started, (HISTORY_CAP + 4) as u64);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn keys_split_on_the_first_colon() {
        assert_eq!(parse_key("Layout:Account-My Layout"), Some(("Layout".into(), "Account-My Layout".into())));
        assert_eq!(parse_key("nocolon"), None);
        assert_eq!(definition("x").keys().len(), 2);
        assert_eq!(split_tests("ATest, BTest\n,"), ["ATest", "BTest"]);
    }

    #[test]
    fn quick_deploy_needs_a_successful_validation_with_an_id() {
        let mut entry = HistoryEntry { succeeded: true, check_only: true, deploy_id: Some("0Af".into()), ..Default::default() };
        assert!(entry.can_quick_deploy());
        entry.check_only = false;
        assert!(!entry.can_quick_deploy());
        entry.check_only = true;
        entry.deploy_id = None;
        assert!(!entry.can_quick_deploy());
    }

    #[test]
    fn time_and_duration_labels() {
        assert_eq!(format_time(0), "1970-01-01 00:00");
        assert_eq!(format_time(1_762_200_000), "2025-11-03 20:00");
        assert_eq!(format_duration(75), "1m 15s");
    }
}
