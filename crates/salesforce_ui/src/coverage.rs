use crate::apex_tests::store::write_json;
use collections::HashMap;
use editor::Editor;
use gpui::{App, BorrowAppContext as _, Global, Hsla};
use language::Point;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use theme::ActiveTheme as _;

pub const THRESHOLD_PERCENT: u32 = 75;
const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClassCoverage {
    pub covered: Vec<u32>,
    pub uncovered: Vec<u32>,
}

impl ClassCoverage {
    pub fn total(&self) -> u32 {
        (self.covered.len() + self.uncovered.len()) as u32
    }
}

pub fn percent(covered: u32, total: u32) -> u32 {
    (f64::from(covered) * 100.0 / f64::from(total)).round() as u32
}

/// Reads `result.coverage.coverage[]` of `sf apex run test --code-coverage --json`: `lines` maps a line number to 1 (covered) or 0.
pub fn parse_coverage(result: &Value) -> Vec<(String, ClassCoverage)> {
    result["coverage"]["coverage"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|class| {
            let name = class["name"].as_str()?.to_string();
            let mut coverage = ClassCoverage::default();
            for (line, hits) in class["lines"].as_object().into_iter().flatten() {
                let line = line.parse().ok()?;
                if hits.as_u64().unwrap_or(0) > 0 { coverage.covered.push(line) } else { coverage.uncovered.push(line) }
            }
            coverage.covered.sort_unstable();
            coverage.uncovered.sort_unstable();
            (coverage.total() > 0).then_some((name, coverage))
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Coverage {
    pub hidden: bool,
    pub classes: BTreeMap<String, ClassCoverage>,
}

impl Coverage {
    /// The newest result of a class replaces the old one; classes the run did not touch stay.
    pub fn merge(&mut self, incoming: Vec<(String, ClassCoverage)>) {
        self.classes.extend(incoming);
    }

    /// Covered and total lines of the classes in `paths` that lie under `folder`.
    pub fn folder_total(&self, paths: &HashMap<String, PathBuf>, folder: &Path) -> Option<(u32, u32)> {
        let (covered, total) = self
            .classes
            .iter()
            .filter(|(name, _)| paths.get(*name).is_some_and(|path| path.starts_with(folder)))
            .fold((0, 0), |(covered, total), (_, class)| (covered + class.covered.len() as u32, total + class.total()));
        (total > 0).then_some((covered, total))
    }
}

#[derive(Serialize, Deserialize)]
struct CoverageFile {
    version: u32,
    #[serde(flatten)]
    coverage: Coverage,
}

pub fn coverage_path(root: &Path) -> PathBuf {
    root.join(".zed/salesforce-coverage.json")
}

pub fn load(root: &Path) -> Coverage {
    std::fs::read_to_string(coverage_path(root))
        .ok()
        .and_then(|text| serde_json::from_str::<CoverageFile>(&text).ok())
        .filter(|file| file.version <= SCHEMA_VERSION)
        .map(|file| file.coverage)
        .unwrap_or_default()
}

fn save(root: &Path, coverage: &Coverage) -> anyhow::Result<()> {
    write_json(&coverage_path(root), &CoverageFile { version: SCHEMA_VERSION, coverage: coverage.clone() })
}

fn collect_apex_files(dir: &Path, files: &mut HashMap<String, PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.filter_map(|entry| entry.ok().map(|entry| entry.path())) {
        if path.is_dir() {
            collect_apex_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "cls" || extension == "trigger")
            && let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
        {
            files.insert(stem.to_string(), path);
        }
    }
}

fn apex_files(root: &Path) -> HashMap<String, PathBuf> {
    let mut files = HashMap::default();
    for dir in crate::inventory::package_dirs(root).unwrap_or_default() {
        collect_apex_files(&root.join(dir), &mut files);
    }
    files
}

struct RootCoverage {
    coverage: Coverage,
    paths: HashMap<String, PathBuf>,
}

impl RootCoverage {
    fn load(root: &Path) -> Self {
        let coverage = load(root);
        let paths = if coverage.classes.is_empty() { HashMap::default() } else { apex_files(root) };
        Self { coverage, paths }
    }
}

#[derive(Default)]
pub struct CoverageCache {
    roots: HashMap<PathBuf, RootCoverage>,
}

impl Global for CoverageCache {}

pub fn init(cx: &mut App) {
    cx.set_global(CoverageCache::default());
}

// `global_mut` notifies every CoverageCache observer, and editors re-read the cache in theirs.
fn root_coverage<'a>(root: &Path, cx: &'a mut App) -> &'a RootCoverage {
    if !cx.global::<CoverageCache>().roots.contains_key(root) {
        cx.global_mut::<CoverageCache>().roots.insert(root.to_path_buf(), RootCoverage::load(root));
    }
    cx.global::<CoverageCache>().roots.get(root).expect("inserted above")
}

fn update(root: &Path, cx: &mut App, change: impl FnOnce(&mut RootCoverage)) -> anyhow::Result<()> {
    root_coverage(root, cx);
    let mut saved = Ok(());
    cx.update_global::<CoverageCache, _>(|cache, _| {
        if let Some(entry) = cache.roots.get_mut(root) {
            change(entry);
            saved = save(root, &entry.coverage);
        }
    });
    saved
}

/// Stores a finished run's coverage; a run that reported none leaves the stored coverage alone.
pub fn record_run(root: &Path, incoming: Vec<(String, ClassCoverage)>, cx: &mut App) -> anyhow::Result<()> {
    if incoming.is_empty() {
        return Ok(());
    }
    update(root, cx, |entry| {
        entry.coverage.merge(incoming);
        entry.coverage.hidden = false;
        entry.paths = apex_files(root);
    })
}

pub fn toggle(root: &Path, cx: &mut App) -> anyhow::Result<()> {
    update(root, cx, |entry| entry.coverage.hidden = !entry.coverage.hidden)
}

pub fn clear(root: &Path, cx: &mut App) -> anyhow::Result<()> {
    update(root, cx, |entry| entry.coverage.classes.clear())
}

pub struct Badge {
    pub text: String,
    pub meets_threshold: bool,
}

fn badge(covered: u32, total: u32) -> Badge {
    let percent = percent(covered, total);
    Badge { text: format!("{percent}% ({covered}/{total})"), meets_threshold: percent >= THRESHOLD_PERCENT }
}

/// The project panel text next to a class, trigger or folder of the project at `root`.
pub fn badge_for(root: &Path, path: &Path, is_dir: bool, cx: &mut App) -> Option<Badge> {
    if cx.try_global::<CoverageCache>().is_none() {
        return None;
    }
    let entry = root_coverage(root, cx);
    if entry.coverage.hidden || entry.coverage.classes.is_empty() {
        return None;
    }
    if is_dir {
        return entry.coverage.folder_total(&entry.paths, path).map(|(covered, total)| badge(covered, total));
    }
    if !path.extension().is_some_and(|extension| extension == "cls" || extension == "trigger") {
        return None;
    }
    let class = entry.coverage.classes.get(path.file_stem()?.to_str()?)?;
    Some(badge(class.covered.len() as u32, class.total()))
}

/// Maps 1-based Apex line numbers to runs of 0-based rows.
pub fn row_ranges(lines: &[u32]) -> Vec<Range<u32>> {
    let mut sorted: Vec<u32> = lines.iter().filter(|line| **line > 0).map(|line| line - 1).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let mut ranges: Vec<Range<u32>> = Vec::new();
    for row in sorted {
        match ranges.last_mut() {
            Some(last) if last.end == row => last.end = row + 1,
            _ => ranges.push(row..row + 1),
        }
    }
    ranges
}

pub struct CoverageToast;

struct CoveredLines;
struct UncoveredLines;

fn covered_color(cx: &App) -> Hsla {
    cx.theme().status().success
}

fn uncovered_color(cx: &App) -> Hsla {
    cx.theme().status().error
}

/// Marks the covered and uncovered lines of the class in `editor`, or removes the marks.
pub fn refresh_gutter(editor: &mut Editor, cx: &mut gpui::Context<Editor>) {
    editor.clear_gutter_highlights::<CoveredLines>(cx);
    editor.clear_gutter_highlights::<UncoveredLines>(cx);
    let Some(path) = editor
        .buffer()
        .read(cx)
        .as_singleton()
        .and_then(|buffer| buffer.read(cx).file()?.as_local().map(|file| file.abs_path(cx)))
    else {
        return;
    };
    let Some(root) = editor.project().and_then(|project| {
        project.read(cx).visible_worktrees(cx).map(|worktree| worktree.read(cx).abs_path().to_path_buf()).find(|root| path.starts_with(root))
    }) else {
        return;
    };
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()).map(str::to_string) else {
        return;
    };
    if !path.extension().is_some_and(|extension| extension == "cls" || extension == "trigger") || cx.try_global::<CoverageCache>().is_none() {
        return;
    }
    let entry = root_coverage(&root, cx);
    if entry.coverage.hidden {
        return;
    }
    let Some(class) = entry.coverage.classes.get(&stem).cloned() else {
        return;
    };
    let snapshot = editor.buffer().read(cx).snapshot(cx);
    let max_row = snapshot.max_point().row;
    let anchors = |lines: &[u32]| {
        row_ranges(lines)
            .into_iter()
            .filter(|range| range.start <= max_row)
            .map(|range| {
                let last = (range.end - 1).min(max_row);
                snapshot.anchor_before(Point::new(range.start, 0))..snapshot.anchor_after(Point::new(last, 0))
            })
            .collect::<Vec<_>>()
    };
    let (covered, uncovered) = (anchors(&class.covered), anchors(&class.uncovered));
    editor.highlight_gutter::<CoveredLines>(covered, covered_color, cx);
    editor.highlight_gutter::<UncoveredLines>(uncovered, uncovered_color, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/apex_test_run_real_coverage.json");
        serde_json::from_str::<Value>(&std::fs::read_to_string(path).unwrap()).unwrap()["result"].clone()
    }

    fn class(covered: &[u32], uncovered: &[u32]) -> ClassCoverage {
        ClassCoverage { covered: covered.to_vec(), uncovered: uncovered.to_vec() }
    }

    #[test]
    fn parses_the_coverage_of_a_real_run() {
        let parsed = parse_coverage(&fixture());
        assert_eq!(parsed, vec![("ZedDemoService".to_string(), class(&[2, 3, 4, 7, 8, 9, 15, 16], &[11]))]);
    }

    #[test]
    fn classes_without_lines_and_runs_without_coverage_are_skipped() {
        assert!(parse_coverage(&serde_json::json!({ "tests": [] })).is_empty());
        let empty = serde_json::json!({ "coverage": { "coverage": [{ "name": "Empty", "lines": {} }] } });
        assert!(parse_coverage(&empty).is_empty());
    }

    #[test]
    fn a_new_run_overwrites_only_the_classes_it_touched() {
        let mut coverage = Coverage::default();
        coverage.merge(vec![("Shared".into(), class(&[1, 2], &[3])), ("Other".into(), class(&[1], &[]))]);
        coverage.merge(vec![("Shared".into(), class(&[3], &[1, 2]))]);
        assert_eq!(coverage.classes["Shared"], class(&[3], &[1, 2]));
        assert_eq!(coverage.classes["Other"], class(&[1], &[]));
        let before = coverage.clone();
        coverage.merge(Vec::new());
        assert_eq!(coverage, before);
    }

    #[test]
    fn folder_total_sums_the_classes_inside() {
        let mut coverage = Coverage::default();
        coverage.merge(vec![("A".into(), class(&[1, 2], &[3])), ("B".into(), class(&[1], &[2])), ("C".into(), class(&[1], &[]))]);
        let paths: HashMap<String, PathBuf> = [("A", "/p/classes/A.cls"), ("B", "/p/classes/B.cls"), ("C", "/p/triggers/C.trigger")]
            .into_iter()
            .map(|(name, path)| (name.to_string(), PathBuf::from(path)))
            .collect();
        assert_eq!(coverage.folder_total(&paths, Path::new("/p/classes")), Some((3, 5)));
        assert_eq!(coverage.folder_total(&paths, Path::new("/p")), Some((4, 6)));
        assert_eq!(coverage.folder_total(&paths, Path::new("/p/lwc")), None);
    }

    #[test]
    fn coverage_survives_a_restart_and_clear_empties_it() {
        let root = std::env::temp_dir().join(format!("zed18_coverage_{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut coverage = Coverage::default();
        coverage.merge(vec![("A".into(), class(&[1], &[2]))]);
        coverage.hidden = true;
        save(&root, &coverage).unwrap();
        assert_eq!(load(&root), coverage);
        coverage.classes.clear();
        save(&root, &coverage).unwrap();
        assert!(load(&root).classes.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_badge_shows_the_percentage_and_the_threshold() {
        assert_eq!(badge(3, 4).text, "75% (3/4)");
        assert!(badge(3, 4).meets_threshold);
        assert!(!badge(2, 3).meets_threshold);
    }

    #[gpui::test]
    fn reading_coverage_does_not_notify_observers(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!("zed_coverage_observers_{}", std::process::id()));
        let class_path = root.join("A.cls");
        cx.update(|cx| {
            init(cx);
            badge_for(&root, &class_path, false, cx);
        });
        cx.run_until_parked();
        let notifications = std::rc::Rc::new(std::cell::Cell::new(0));
        cx.update(|cx| {
            let notifications = notifications.clone();
            cx.observe_global::<CoverageCache>(move |_| notifications.set(notifications.get() + 1)).detach();
        });
        cx.update(|cx| {
            badge_for(&root, &class_path, false, cx);
            badge_for(&root, &root, true, cx);
        });
        cx.run_until_parked();
        assert_eq!(notifications.get(), 0);
    }

    #[test]
    fn lines_group_into_row_ranges() {
        assert_eq!(row_ranges(&[3, 4, 5, 9, 4]), [2..5, 8..9]);
        assert!(row_ranges(&[]).is_empty());
    }
}
