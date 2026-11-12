use super::{TestResult, find_apex_file};
use apex_replay::{Replay, server::file_key};
use serde_json::{Map, Value, json};
use collections::HashMap;
use std::path::Path;
use task::DebugScenario;

pub const ADAPTER: &str = "ApexReplay";

/// The log the debug session replays and the test it belongs to.
#[derive(Debug, PartialEq)]
pub struct DebugTarget {
    pub test: String,
    pub log: String,
}

/// The first test of the run that has a log; the error names why there is nothing to debug.
pub fn debug_target(results: &[TestResult], logs: &HashMap<String, String>) -> Result<DebugTarget, String> {
    let Some(first) = results.first() else {
        return Err("The run returned no test results, so there is no log to debug".to_string());
    };
    results
        .iter()
        .find_map(|result| {
            let log = logs.get(result.log_id.as_ref()?)?;
            Some(DebugTarget { test: result.full_name(), log: log.clone() })
        })
        .ok_or_else(|| format!("No log for {}: the org wrote none for this run", first.full_name()))
}

/// Maps each source file key in the log to the file in the project.
pub fn sources(root: &Path, log: &str) -> Map<String, Value> {
    let mut sources = Map::new();
    for step in Replay::parse(log).steps {
        let key = file_key(&step.typeref);
        if sources.contains_key(&key) {
            continue;
        }
        let name = key.strip_prefix("__sfdc_trigger/").unwrap_or(&key);
        if let Some(path) = find_apex_file(root, name) {
            sources.insert(key, Value::String(path.to_string_lossy().into_owned()));
        }
    }
    sources
}

pub fn scenario(test: &str, log_file: &Path, sources: Map<String, Value>) -> DebugScenario {
    DebugScenario {
        adapter: ADAPTER.into(),
        label: format!("Debug {test}").into(),
        build: None,
        config: json!({
            "request": "launch",
            "logFile": log_file.to_string_lossy(),
            "sources": sources,
        }),
        tcp_connection: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apex_tests::Outcome;

    fn result(method: &str, log_id: Option<&str>) -> TestResult {
        TestResult {
            namespace: None,
            class: "FooTest".into(),
            method: method.into(),
            outcome: Outcome::Pass,
            run_time_ms: 1,
            message: None,
            stack_trace: None,
            log_id: log_id.map(str::to_string),
        }
    }

    fn logs(entries: &[(&str, &str)]) -> HashMap<String, String> {
        entries.iter().map(|(id, body)| (id.to_string(), body.to_string())).collect()
    }

    #[test]
    fn the_first_test_with_a_log_is_debugged() {
        let results = [result("a", None), result("b", Some("07L2")), result("c", Some("07L3"))];
        let target = debug_target(&results, &logs(&[("07L2", "log b"), ("07L3", "log c")]));
        assert_eq!(target, Ok(DebugTarget { test: "FooTest.b".into(), log: "log b".into() }));
    }

    #[test]
    fn a_run_without_a_log_names_the_test_and_the_reason() {
        let message = debug_target(&[result("a", None)], &logs(&[])).unwrap_err();
        assert!(message.contains("FooTest.a") && message.contains("wrote none"), "{message}");
        let message = debug_target(&[result("a", Some("07L1"))], &logs(&[])).unwrap_err();
        assert!(message.contains("FooTest.a"), "{message}");
    }

    #[test]
    fn a_run_without_results_has_no_log_to_debug() {
        let message = debug_target(&[], &logs(&[])).unwrap_err();
        assert!(message.contains("no test results"), "{message}");
    }

    #[test]
    fn sources_map_logged_classes_to_project_files() {
        let root = std::env::temp_dir().join(format!("zed-apex-debug-{}", std::process::id()));
        let classes = root.join("force-app/classes");
        std::fs::create_dir_all(&classes).unwrap();
        std::fs::write(root.join("sfdx-project.json"), r#"{"packageDirectories":[{"path":"force-app"}]}"#).unwrap();
        std::fs::write(classes.join("Outer.cls"), "").unwrap();
        let log = "62.0 APEX_CODE,FINEST\n\
            10:00:00.0 (1)|CODE_UNIT_STARTED|[EXTERNAL]|01p|Outer$Inner.run()\n\
            10:00:00.0 (2)|STATEMENT_EXECUTE|[3]\n\
            10:00:00.0 (3)|METHOD_ENTRY|[3]|01p|Missing.go()\n\
            10:00:00.0 (4)|STATEMENT_EXECUTE|[1]\n";
        let found = sources(&root, log);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found["Outer"], Value::String(classes.join("Outer.cls").to_string_lossy().into_owned()));
    }

    #[test]
    fn the_scenario_launches_the_replay_adapter_with_the_log() {
        let scenario = scenario("FooTest.a", Path::new("/tmp/x.log"), Map::new());
        assert_eq!(scenario.adapter, ADAPTER);
        assert_eq!(scenario.label, "Debug FooTest.a");
        assert_eq!(scenario.config["request"], "launch");
        assert_eq!(scenario.config["logFile"], "/tmp/x.log");
    }
}
