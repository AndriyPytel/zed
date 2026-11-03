use serde_json::Value;

#[derive(Debug, Default, PartialEq)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub nodes: Vec<TreeNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TreeNode {
    pub depth: usize,
    pub label: String,
    pub value: Option<String>,
    pub subtree_len: usize,
}

impl TreeNode {
    pub fn has_children(&self) -> bool {
        self.subtree_len > 1
    }
}

pub fn parse_result(result: &Value) -> QueryResult {
    let records = result["records"]
        .as_array()
        .or_else(|| result["searchRecords"].as_array());
    parse_records(records.map(Vec::as_slice).unwrap_or_default())
}

pub fn parse_records(records: &[Value]) -> QueryResult {
    let mut out = QueryResult::default();
    let mut flat_rows: Vec<Vec<(String, String)>> = Vec::new();
    for (index, record) in records.iter().enumerate() {
        let mut flat = Vec::new();
        flatten(record, "", &mut flat);
        for (key, _) in &flat {
            if !out.columns.contains(key) {
                out.columns.push(key.clone());
            }
        }
        flat_rows.push(flat);
        push_record(record, 0, Some(index), &mut out.nodes);
    }
    out.rows = flat_rows
        .into_iter()
        .map(|flat| {
            out.columns
                .iter()
                .map(|column| {
                    flat.iter()
                        .find(|(key, _)| key == column)
                        .map(|(_, value)| value.clone())
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();
    out
}

fn scalar(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn is_subquery(value: &Value) -> bool {
    value["records"].is_array()
}

fn is_record(value: &Value) -> bool {
    value.get("attributes").is_some()
}

fn flatten(record: &Value, prefix: &str, out: &mut Vec<(String, String)>) {
    let Some(fields) = record.as_object() else {
        return;
    };
    for (key, value) in fields {
        if key == "attributes" {
            continue;
        }
        let name = format!("{prefix}{key}");
        if is_subquery(value) {
            let count = value["records"].as_array().map_or(0, Vec::len);
            out.push((name, format!("({count} records)")));
        } else if is_record(value) {
            flatten(value, &format!("{name}."), out);
        } else {
            out.push((name, scalar(value)));
        }
    }
}

fn record_label(record: &Value, index: Option<usize>) -> String {
    let kind = record["attributes"]["type"].as_str().unwrap_or("Record");
    let name = ["Name", "Id"]
        .iter()
        .find_map(|key| record[*key].as_str())
        .map(str::to_string)
        .or_else(|| index.map(|index| format!("{}", index + 1)))
        .unwrap_or_default();
    format!("{kind} {name}").trim_end().to_string()
}

fn push_record(record: &Value, depth: usize, index: Option<usize>, nodes: &mut Vec<TreeNode>) {
    let start = nodes.len();
    nodes.push(TreeNode {
        depth,
        label: record_label(record, index),
        value: None,
        subtree_len: 0,
    });
    if let Some(fields) = record.as_object() {
        for (key, value) in fields.iter().filter(|(key, _)| *key != "attributes") {
            if is_subquery(value) {
                let children = value["records"].as_array().map(Vec::as_slice).unwrap_or_default();
                let at = nodes.len();
                nodes.push(TreeNode {
                    depth: depth + 1,
                    label: format!("{key} ({})", children.len()),
                    value: None,
                    subtree_len: 0,
                });
                for (child_index, child) in children.iter().enumerate() {
                    push_record(child, depth + 2, Some(child_index), nodes);
                }
                nodes[at].subtree_len = nodes.len() - at;
            } else if is_record(value) {
                let at = nodes.len();
                nodes.push(TreeNode {
                    depth: depth + 1,
                    label: key.clone(),
                    value: None,
                    subtree_len: 0,
                });
                push_fields(value, depth + 2, nodes);
                nodes[at].subtree_len = nodes.len() - at;
            } else {
                nodes.push(TreeNode {
                    depth: depth + 1,
                    label: key.clone(),
                    value: Some(scalar(value)),
                    subtree_len: 1,
                });
            }
        }
    }
    nodes[start].subtree_len = nodes.len() - start;
}

fn push_fields(record: &Value, depth: usize, nodes: &mut Vec<TreeNode>) {
    let Some(fields) = record.as_object() else {
        return;
    };
    for (key, value) in fields.iter().filter(|(key, _)| *key != "attributes") {
        if is_record(value) {
            let at = nodes.len();
            nodes.push(TreeNode {
                depth,
                label: key.clone(),
                value: None,
                subtree_len: 0,
            });
            push_fields(value, depth + 1, nodes);
            nodes[at].subtree_len = nodes.len() - at;
        } else {
            nodes.push(TreeNode {
                depth,
                label: key.clone(),
                value: Some(scalar(value)),
                subtree_len: 1,
            });
        }
    }
}

pub fn visible_nodes(nodes: &[TreeNode], collapsed: &collections::HashSet<usize>) -> Vec<usize> {
    let mut visible = Vec::new();
    let mut index = 0;
    while index < nodes.len() {
        visible.push(index);
        index += if collapsed.contains(&index) {
            nodes[index].subtree_len
        } else {
            1
        };
    }
    visible
}

pub fn is_sosl(query: &str) -> bool {
    query
        .trim_start()
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("find"))
}

pub fn console_text(query: &str, outcome: &Result<usize, String>) -> String {
    match outcome {
        Ok(rows) => format!("Executing:\n{}\n{rows} rows returned.", query.trim()),
        Err(error) => format!("Executing:\n{}\n{error}", query.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sf::parse_envelope;

    fn fixture(name: &str) -> Value {
        let text = std::fs::read(format!(
            "{}/tests/fixtures/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        parse_envelope(&text, "").unwrap()
    }

    #[test]
    fn flattens_relationships_and_subqueries() {
        let result = parse_result(&fixture("query_relationships"));
        assert_eq!(result.columns, ["Id", "Name", "Owner.Name", "Contacts"]);
        assert_eq!(result.rows.len(), 3);
        assert_eq!(result.rows[0][2], "Andrii Pytel");
        assert_eq!(result.rows[0][3], "");
        assert_eq!(result.rows[1][3], "(2 records)");
    }

    #[test]
    fn tree_nests_relationship_and_subquery_records() {
        let result = parse_result(&fixture("query_relationships"));
        let roots: Vec<_> = result.nodes.iter().filter(|node| node.depth == 0).collect();
        assert_eq!(roots.len(), 3);
        assert_eq!(roots[1].label, "Account Edge Communications");
        let contacts = result.nodes.iter().find(|node| node.label == "Contacts (2)").unwrap();
        assert_eq!(contacts.depth, 1);
        assert!(contacts.has_children());
        assert!(result.nodes.iter().any(|node| node.label == "Contact Gonzalez" || node.label.starts_with("Contact 003")));
        let collapsed = result
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.depth == 0)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(visible_nodes(&result.nodes, &collapsed).len(), 3);
        assert_eq!(visible_nodes(&result.nodes, &Default::default()).len(), result.nodes.len());
    }

    #[test]
    fn aggregate_and_search_shapes() {
        let aggregate = parse_result(&fixture("query_aggregate"));
        assert_eq!(aggregate.columns, ["Type", "c"]);
        assert_eq!(aggregate.rows[1], ["Customer - Direct", "7"]);
        let search = parse_result(&fixture("search"));
        assert_eq!(search.columns, ["Id", "Name"]);
        assert_eq!(search.rows.len(), 1);
    }

    #[test]
    fn sosl_detection_and_console() {
        assert!(is_sosl("  find {x} in all fields"));
        assert!(!is_sosl("SELECT Id FROM Account"));
        assert!(!is_sosl("fi"));
        assert_eq!(
            console_text("SELECT Id FROM A\n", &Ok(3)),
            "Executing:\nSELECT Id FROM A\n3 rows returned."
        );
    }
}
