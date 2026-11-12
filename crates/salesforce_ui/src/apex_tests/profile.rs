use super::TestResult;
use crate::log_parser::{LogTree, parse};

#[derive(Clone, Debug, PartialEq)]
pub struct ProfiledMethod {
    pub name: String,
    pub run_time_ms: u64,
    pub log_id: Option<String>,
    pub line: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProfiledQuery {
    pub method: String,
    pub query: String,
    pub duration_ms: u64,
    pub rows: Option<u64>,
    pub log_id: String,
    pub line: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    pub methods: Vec<ProfiledMethod>,
    pub queries: Vec<ProfiledQuery>,
}

impl Profile {
    pub fn is_empty(&self) -> bool {
        self.methods.is_empty()
    }
}

/// Methods and SOQL queries of the run, slowest first. A query belongs to the test whose code unit encloses it,
/// else to the first test that uses the log.
pub fn build_profile(results: &[TestResult], logs: &[(String, String)]) -> Profile {
    let mut methods: Vec<ProfiledMethod> = results
        .iter()
        .map(|result| ProfiledMethod {
            name: result.full_name(),
            run_time_ms: result.run_time_ms,
            log_id: result.log_id.clone(),
            line: method_line(&result.full_name(), result.log_id.as_deref(), logs),
        })
        .collect();
    methods.sort_by(|a, b| b.run_time_ms.cmp(&a.run_time_ms));
    let mut queries: Vec<ProfiledQuery> = logs.iter().flat_map(|(id, body)| log_queries(id, body, results)).collect();
    queries.sort_by(|a, b| b.duration_ms.cmp(&a.duration_ms));
    Profile { methods, queries }
}

fn method_line(name: &str, log_id: Option<&str>, logs: &[(String, String)]) -> Option<usize> {
    let (_, body) = logs.iter().find(|(id, _)| Some(id.as_str()) == log_id)?;
    parse(body).iter().position(|line| line.event == "CODE_UNIT_STARTED" && super::code_unit_name(&line.rest) == name)
}

fn log_queries(log_id: &str, body: &str, results: &[TestResult]) -> Vec<ProfiledQuery> {
    let lines = parse(body);
    let tree = LogTree::build(&lines);
    let owner = results.iter().find(|result| result.log_id.as_deref() == Some(log_id)).map(TestResult::full_name);
    let mut current: Option<&str> = None;
    let mut starts: Vec<(usize, Option<&str>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let name = super::code_unit_name(&line.rest);
        let is_test = results.iter().any(|result| result.full_name() == name);
        match line.event.as_str() {
            "CODE_UNIT_STARTED" if is_test => current = Some(name),
            "CODE_UNIT_FINISHED" if current == Some(name) => current = None,
            "SOQL_EXECUTE_BEGIN" => starts.push((index, current)),
            _ => {}
        }
    }
    tree.nodes
        .iter()
        .filter(|node| lines[node.line].event == "SOQL_EXECUTE_BEGIN")
        .filter_map(|node| {
            let query = lines[node.line].rest.splitn(3, '|').nth(2)?.split_whitespace().collect::<Vec<_>>().join(" ");
            let method = starts.iter().find(|(line, _)| *line == node.line)?.1.map(str::to_string).or_else(|| owner.clone())?;
            let rows = node
                .close_line
                .and_then(|close| lines[close].rest.split_once("Rows:"))
                .and_then(|(_, rows)| rows.trim().parse().ok());
            Some(ProfiledQuery {
                method,
                query,
                duration_ms: node.duration_nanos.unwrap_or(0) / 1_000_000,
                rows,
                log_id: log_id.to_string(),
                line: node.line,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apex_tests::Outcome;

    const LOG: &str = include_str!("../../tests/fixtures/apex_profile.log");

    fn result(method: &str, run_time_ms: u64, log_id: &str) -> TestResult {
        TestResult {
            namespace: None,
            class: "FslSlotTest".into(),
            method: method.into(),
            outcome: Outcome::Pass,
            run_time_ms,
            message: None,
            stack_trace: None,
            log_id: Some(log_id.into()),
        }
    }

    fn profile() -> Profile {
        let results = [result("fastMethod", 7, "07L1"), result("slowMethod", 490, "07L1")];
        build_profile(&results, &[("07L1".to_string(), LOG.to_string())])
    }

    #[test]
    fn a_real_class_log_profiles_its_methods_and_query() {
        let log = include_str!("../../tests/fixtures/apex_test_real_class_run.log").to_string();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/apex_test_run_real_log.json");
        let run: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut results = crate::apex_tests::parse_run(&run["result"]).results;
        let logs = [("07L1".to_string(), log)];
        crate::apex_tests::assign_logs(&mut results, &logs);
        let profile = build_profile(&results, &logs);
        assert!(profile.methods.iter().all(|method| method.line.is_some()));
        assert_eq!(profile.queries.len(), 1);
        assert_eq!(profile.queries[0].method, "ZedDemoLogTest.queriesAccounts");
        assert_eq!(profile.queries[0].query, "SELECT Id FROM Account LIMIT 5");
    }

    #[test]
    fn methods_are_ranked_by_time() {
        let names: Vec<_> = profile().methods.iter().map(|method| (method.name.clone(), method.run_time_ms)).collect();
        assert_eq!(names, [("FslSlotTest.slowMethod".to_string(), 490), ("FslSlotTest.fastMethod".to_string(), 7)]);
    }

    #[test]
    fn a_method_points_at_its_code_unit_line() {
        let method = &profile().methods[0];
        assert_eq!(method.log_id.as_deref(), Some("07L1"));
        assert_eq!(parse(LOG)[method.line.unwrap()].rest.rsplit('|').next(), Some("FslSlotTest.slowMethod"));
    }

    #[test]
    fn queries_are_ranked_with_text_time_rows_and_method() {
        let queries = profile().queries;
        let summary: Vec<_> = queries.iter().map(|query| (query.method.as_str(), query.duration_ms, query.rows)).collect();
        assert_eq!(
            summary,
            [
                ("FslSlotTest.slowMethod", 400, Some(150)),
                ("FslSlotTest.slowMethod", 40, Some(3)),
                ("FslSlotTest.fastMethod", 1, Some(1)),
            ]
        );
        assert_eq!(queries[0].query, "SELECT Id, Name FROM ServiceAppointment WHERE Status = 'Scheduled'");
    }

    #[test]
    fn a_query_points_at_its_log_line() {
        let query = &profile().queries[0];
        assert_eq!(query.log_id, "07L1");
        assert_eq!(parse(LOG)[query.line].event, "SOQL_EXECUTE_BEGIN");
        assert!(parse(LOG)[query.line].rest.starts_with("[20]"));
    }

    #[test]
    fn a_query_outside_any_test_code_unit_belongs_to_the_log_owner() {
        let log = "10:00:00.0 (1000000)|SOQL_EXECUTE_BEGIN|[1]|Aggregations:0|SELECT Id FROM Lead\n10:00:00.0 (3000000)|SOQL_EXECUTE_END|[1]|Rows:0\n";
        let profile = build_profile(&[result("only", 5, "07L9")], &[("07L9".to_string(), log.to_string())]);
        assert_eq!(profile.queries[0].method, "FslSlotTest.only");
        assert_eq!(profile.queries[0].duration_ms, 2);
    }

    #[test]
    fn a_run_without_logs_still_ranks_methods() {
        let profile = build_profile(&[result("only", 5, "07L9")], &[]);
        assert_eq!(profile.methods.len(), 1);
        assert!(profile.queries.is_empty());
    }
}
