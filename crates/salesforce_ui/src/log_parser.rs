use collections::HashSet;

#[derive(Debug, Clone, PartialEq)]
pub struct LogLine {
    pub time: String,
    pub nanos: Option<u64>,
    pub event: String,
    pub rest: String,
}

impl LogLine {
    pub fn text(&self) -> String {
        if self.event.is_empty() {
            return self.rest.clone();
        }
        format!("{} ({})|{}|{}", self.time, self.nanos.unwrap_or(0), self.event, self.rest)
    }
}

pub fn parse(text: &str) -> Vec<LogLine> {
    let mut lines: Vec<LogLine> = Vec::new();
    for raw in text.lines() {
        match parse_line(raw) {
            Some(line) => lines.push(line),
            None => match lines.last_mut() {
                Some(previous) if !previous.event.is_empty() => {
                    previous.rest.push('\n');
                    previous.rest.push_str(raw);
                }
                _ => lines.push(LogLine {
                    time: String::new(),
                    nanos: None,
                    event: String::new(),
                    rest: raw.to_string(),
                }),
            },
        }
    }
    lines
}

fn parse_line(raw: &str) -> Option<LogLine> {
    let (stamp, after) = raw.split_once('|')?;
    let (time, nanos) = stamp.split_once(" (")?;
    let nanos = nanos.strip_suffix(')')?.parse::<u64>().ok()?;
    let bytes = time.as_bytes();
    let well_formed = bytes.len() >= 8
        && bytes[2] == b':'
        && bytes[5] == b':'
        && bytes.iter().all(|b| b.is_ascii_digit() || matches!(b, b':' | b'.'));
    if !well_formed {
        return None;
    }
    let (event, rest) = after.split_once('|').unwrap_or((after, ""));
    Some(LogLine {
        time: time.to_string(),
        nanos: Some(nanos),
        event: event.to_string(),
        rest: rest.to_string(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Boundary<'a> {
    Open(&'a str),
    Close(&'a str),
    Leaf,
}

fn boundary(event: &str) -> Boundary<'_> {
    match event {
        "CALLOUT_REQUEST" => return Boundary::Open("CALLOUT"),
        "CALLOUT_RESPONSE" => return Boundary::Close("CALLOUT"),
        _ => {}
    }
    for suffix in ["_BEGIN", "_STARTED", "_ENTRY"] {
        if let Some(base) = event.strip_suffix(suffix) {
            return Boundary::Open(base);
        }
    }
    for suffix in ["_END", "_FINISHED", "_EXIT"] {
        if let Some(base) = event.strip_suffix(suffix) {
            return Boundary::Close(base);
        }
    }
    Boundary::Leaf
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub line: usize,
    pub close_line: Option<usize>,
    pub depth: usize,
    pub has_children: bool,
    pub duration_nanos: Option<u64>,
}

#[derive(Debug, Default, Clone)]
pub struct LogTree {
    pub nodes: Vec<Node>,
}

impl LogTree {
    pub fn build(lines: &[LogLine]) -> Self {
        let mut nodes: Vec<Node> = Vec::new();
        let mut open: Vec<(usize, &str)> = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            match boundary(&line.event) {
                Boundary::Close(base) => {
                    if let Some(position) = open.iter().rposition(|(_, name)| *name == base) {
                        let (node_index, _) = open[position];
                        open.truncate(position);
                        let node = &mut nodes[node_index];
                        node.close_line = Some(index);
                        node.duration_nanos = lines[node.line]
                            .nanos
                            .zip(line.nanos)
                            .map(|(start, end)| end.saturating_sub(start));
                        continue;
                    }
                    nodes.push(leaf(index, open.len()));
                }
                Boundary::Open(base) => {
                    mark_parent(&mut nodes, &open);
                    open.push((nodes.len(), base));
                    nodes.push(leaf(index, open.len() - 1));
                }
                Boundary::Leaf => {
                    mark_parent(&mut nodes, &open);
                    nodes.push(leaf(index, open.len()));
                }
            }
        }
        Self { nodes }
    }

    pub fn visible(&self, collapsed: &HashSet<usize>) -> Vec<usize> {
        let mut rows = Vec::new();
        let mut skip_below: Option<usize> = None;
        for (index, node) in self.nodes.iter().enumerate() {
            if let Some(depth) = skip_below {
                if node.depth > depth {
                    continue;
                }
                skip_below = None;
            }
            rows.push(index);
            if node.has_children && collapsed.contains(&index) {
                skip_below = Some(node.depth);
            }
        }
        rows
    }
}

fn leaf(line: usize, depth: usize) -> Node {
    Node {
        line,
        close_line: None,
        depth,
        has_children: false,
        duration_nanos: None,
    }
}

fn mark_parent(nodes: &mut [Node], open: &[(usize, &str)]) {
    if let Some((parent, _)) = open.last() {
        nodes[*parent].has_children = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "64.0 APEX_CODE,FINEST;DB,INFO\n\
12:00:00.0 (1000)|EXECUTION_STARTED\n\
12:00:00.0 (2000)|CODE_UNIT_STARTED|[EXTERNAL]|execute_anonymous_apex\n\
12:00:00.0 (3000)|SOQL_EXECUTE_BEGIN|[1]|Aggregations:0|SELECT Id\n\
12:00:00.0 (9000)|SOQL_EXECUTE_END|[1]|Rows:2\n\
12:00:00.0 (9500)|USER_DEBUG|[2]|DEBUG|line one\n\
continued line\n\
12:00:00.0 (10000)|CODE_UNIT_FINISHED|execute_anonymous_apex\n\
12:00:00.0 (11000)|EXECUTION_FINISHED\n";

    #[test]
    fn parses_lines_and_continuations() {
        let lines = parse(LOG);
        assert_eq!(lines.len(), 8);
        assert_eq!(lines[0].event, "");
        assert_eq!(lines[1].event, "EXECUTION_STARTED");
        assert_eq!(lines[1].nanos, Some(1000));
        let debug = &lines[5];
        assert_eq!(debug.event, "USER_DEBUG");
        assert_eq!(debug.rest, "[2]|DEBUG|line one\ncontinued line");
    }

    #[test]
    fn nests_and_pairs_boundaries() {
        let lines = parse(LOG);
        let tree = LogTree::build(&lines);
        let depths: Vec<_> = tree.nodes.iter().map(|n| (lines[n.line].event.as_str(), n.depth)).collect();
        assert_eq!(
            depths,
            vec![
                ("", 0),
                ("EXECUTION_STARTED", 0),
                ("CODE_UNIT_STARTED", 1),
                ("SOQL_EXECUTE_BEGIN", 2),
                ("USER_DEBUG", 2),
            ]
        );
        let soql = &tree.nodes[3];
        assert_eq!(soql.close_line, Some(4));
        assert_eq!(soql.duration_nanos, Some(6000));
        assert!(tree.nodes[2].has_children);
        assert!(!soql.has_children);
    }

    #[test]
    fn collapsing_hides_descendants() {
        let lines = parse(LOG);
        let tree = LogTree::build(&lines);
        let collapsed: HashSet<usize> = [2].into_iter().collect();
        assert_eq!(tree.visible(&collapsed), vec![0, 1, 2]);
        assert_eq!(tree.visible(&HashSet::default()).len(), 5);
    }

    #[test]
    fn callout_pairs_and_unmatched_close_is_leaf() {
        let lines = parse(
            "12:00:00.0 (1)|CALLOUT_REQUEST|[1]|req\n12:00:00.0 (5)|CALLOUT_RESPONSE|[1]|res\n12:00:00.0 (6)|METHOD_EXIT|[1]|foo\n",
        );
        let tree = LogTree::build(&lines);
        assert_eq!(tree.nodes.len(), 2);
        assert_eq!(tree.nodes[0].duration_nanos, Some(4));
        assert_eq!(tree.nodes[1].depth, 0);
    }
}
