use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: u32 = 1;
pub const AD_HOC: &str = "(ad hoc)";
pub const HISTORY_LIMIT: usize = 20;

/// A test run: a saved one carries its name, a one-off carries [`AD_HOC`]. `org` is an alias or
/// username; `None` means the project's default org.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedRun {
    pub name: String,
    pub org: Option<String>,
    pub tests: Vec<String>,
    pub coverage: bool,
}

impl SavedRun {
    pub fn ad_hoc(tests: Vec<String>, coverage: bool) -> Self {
        Self { name: AD_HOC.to_string(), org: None, tests, coverage }
    }

    pub fn is_ad_hoc(&self) -> bool {
        self.name == AD_HOC
    }

    pub fn args(&self, username: &str) -> Vec<String> {
        super::run_args(&self.tests, self.coverage, username)
    }
}

pub fn split_tests(text: &str) -> Vec<String> {
    let mut tests: Vec<String> = Vec::new();
    for test in text.split([',', '\n']).map(str::trim).filter(|test| !test.is_empty()) {
        if !tests.iter().any(|existing| existing == test) {
            tests.push(test.to_string());
        }
    }
    tests
}

#[derive(Serialize, Deserialize)]
struct RunsFile {
    version: u32,
    runs: Vec<SavedRun>,
}

pub fn saved_runs_path(root: &Path) -> PathBuf {
    root.join(".zed/salesforce-test-runs.json")
}

pub fn history_path(root: &Path) -> PathBuf {
    root.join(".zed/salesforce-test-history.json")
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

fn read_runs(path: &Path) -> Result<Vec<SavedRun>> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(Vec::new());
    };
    let file: RunsFile = serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
    if file.version > SCHEMA_VERSION {
        bail!("{} has schema version {}, this build reads {}", path.display(), file.version, SCHEMA_VERSION);
    }
    Ok(file.runs)
}

pub fn load_saved(root: &Path) -> Result<Vec<SavedRun>> {
    read_runs(&saved_runs_path(root))
}

pub fn save_saved(root: &Path, runs: &[SavedRun]) -> Result<()> {
    let mut sorted = runs.to_vec();
    sorted.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
    write_json(&saved_runs_path(root), &RunsFile { version: SCHEMA_VERSION, runs: sorted })
}

/// Replaces the run called `replacing` (the old name when renaming) or adds a new one.
/// Fails when the new name belongs to another saved run.
pub fn upsert(runs: &mut Vec<SavedRun>, run: SavedRun, replacing: Option<&str>) -> Result<()> {
    let target = replacing.unwrap_or(&run.name);
    if run.name != target && runs.iter().any(|existing| existing.name == run.name) {
        bail!("A saved run named \"{}\" already exists", run.name);
    }
    match runs.iter_mut().find(|existing| existing.name == target) {
        Some(existing) => *existing = run,
        None if replacing.is_some() => bail!("The saved run \"{target}\" no longer exists"),
        None => runs.push(run),
    }
    Ok(())
}

pub fn validate_name(runs: &[SavedRun], name: &str, replacing: Option<&str>) -> Result<(), String> {
    if name.is_empty() {
        return Err("Name is required".to_string());
    }
    if name == AD_HOC {
        return Err(format!("\"{AD_HOC}\" is reserved for one-off runs"));
    }
    if replacing != Some(name) && runs.iter().any(|run| run.name == name) {
        return Err(format!("A saved run named \"{name}\" already exists"));
    }
    Ok(())
}

/// Appends `entry` and keeps only the latest `limit` entries.
pub fn push_history(history: &mut Vec<SavedRun>, entry: SavedRun, limit: usize) {
    history.push(entry);
    if history.len() > limit {
        history.drain(..history.len() - limit);
    }
}

pub fn load_history(root: &Path) -> Vec<SavedRun> {
    read_runs(&history_path(root)).unwrap_or_default()
}

pub fn append_history(root: &Path, entry: SavedRun, limit: usize) -> Result<Vec<SavedRun>> {
    let mut history = load_history(root);
    push_history(&mut history, entry, limit);
    write_json(&history_path(root), &RunsFile { version: SCHEMA_VERSION, runs: history.clone() })?;
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(name: &str) -> SavedRun {
        SavedRun {
            name: name.into(),
            org: Some("FSL_Playground".into()),
            tests: vec!["AccountTest".into(), "OrderTest.skipsClosed".into()],
            coverage: true,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zed-sf-test-runs-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        dir
    }

    #[test]
    fn saved_runs_round_trip_sorted_by_name() {
        let root = scratch("saved");
        assert!(load_saved(&root).unwrap().is_empty());
        save_saved(&root, &[saved("b suite"), saved("A smoke")]).unwrap();
        let loaded = load_saved(&root).unwrap();
        assert_eq!(loaded.iter().map(|run| run.name.as_str()).collect::<Vec<_>>(), ["A smoke", "b suite"]);
        assert_eq!(loaded[0], saved("A smoke"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_newer_schema_is_refused() {
        let root = scratch("schema");
        std::fs::create_dir_all(root.join(".zed")).unwrap();
        std::fs::write(saved_runs_path(&root), r#"{"version": 9, "runs": []}"#).unwrap();
        assert!(load_saved(&root).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn editing_renames_and_replaces_in_place() {
        let mut runs = vec![saved("one"), saved("two")];
        let mut edited = saved("uno");
        edited.coverage = false;
        edited.org = None;
        upsert(&mut runs, edited.clone(), Some("one")).unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0], edited);
        assert!(upsert(&mut runs, saved("two"), Some("uno")).is_err());
        assert!(upsert(&mut runs, saved("x"), Some("missing")).is_err());
        upsert(&mut runs, saved("new"), None).unwrap();
        assert_eq!(runs.len(), 3);
    }

    #[test]
    fn names_are_validated() {
        let runs = vec![saved("one")];
        assert!(validate_name(&runs, "", None).is_err());
        assert!(validate_name(&runs, AD_HOC, None).is_err());
        assert!(validate_name(&runs, "one", None).is_err());
        assert!(validate_name(&runs, "one", Some("one")).is_ok());
        assert!(validate_name(&runs, "two", Some("one")).is_ok());
    }

    #[test]
    fn history_keeps_the_latest_runs_and_ad_hoc_entries() {
        let root = scratch("history");
        for index in 0..5 {
            let entry = if index == 4 {
                SavedRun::ad_hoc(vec!["LastTest".into()], false)
            } else {
                SavedRun { name: format!("run {index}"), ..saved("x") }
            };
            append_history(&root, entry, 3).unwrap();
        }
        let history = load_history(&root);
        assert_eq!(history.iter().map(|run| run.name.as_str()).collect::<Vec<_>>(), ["run 2", "run 3", AD_HOC]);
        assert!(history[2].is_ad_hoc());
        assert_eq!(history[2].tests, ["LastTest"]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_run_without_tests_round_trips_and_an_older_file_without_the_field_loads() {
        let root = scratch("all-tests");
        let all_tests = SavedRun { tests: Vec::new(), ..saved("all") };
        save_saved(&root, &[all_tests.clone()]).unwrap();
        assert_eq!(load_saved(&root).unwrap(), [all_tests]);
        std::fs::write(saved_runs_path(&root), r#"{"version":1,"runs":[{"name":"old","org":null,"coverage":false}]}"#).unwrap();
        assert!(load_saved(&root).unwrap()[0].tests.is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn arguments_come_from_exactly_the_saved_list() {
        assert_eq!(
            saved("x").args("dev@x.com"),
            [
                "apex", "run", "test", "--wait", "30", "--tests", "AccountTest", "--tests",
                "OrderTest.skipsClosed", "--code-coverage", "--target-org", "dev@x.com"
            ]
        );
        assert!(!SavedRun::ad_hoc(vec!["A".into()], false).args("u").contains(&"--code-coverage".to_string()));
    }

    #[test]
    fn test_lists_are_split_and_deduplicated() {
        assert_eq!(split_tests("ATest, B.m\n,ATest\n"), ["ATest", "B.m"]);
    }
}
