use std::collections::BTreeMap;

pub type Key = (String, String);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    LocalOnly,
    Both,
    ServerOnly,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Filters {
    pub local_only: bool,
    pub both: bool,
    pub server_only: bool,
}

impl Filters {
    pub fn allows(&self, status: Status) -> bool {
        match status {
            Status::LocalOnly => self.local_only,
            Status::Both => self.both,
            Status::ServerOnly => self.server_only,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Check {
    None,
    Some,
    All,
}

#[derive(Clone, Debug)]
pub enum NodeKind {
    Root,
    Type,
    Component { key: Key, status: Status },
}

#[derive(Clone, Debug)]
pub struct Node {
    pub label: String,
    pub kind: NodeKind,
    pub depth: usize,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub expanded: bool,
    pub checked: bool,
}

pub fn classify(local: &[Key], server: &[Key]) -> Vec<(Key, Status)> {
    let mut joined: BTreeMap<Key, Status> = BTreeMap::new();
    for key in local {
        joined.insert(key.clone(), Status::LocalOnly);
    }
    for key in server {
        joined
            .entry(key.clone())
            .and_modify(|status| *status = Status::Both)
            .or_insert(Status::ServerOnly);
    }
    joined.into_iter().collect()
}

pub struct Tree {
    pub nodes: Vec<Node>,
}

impl Tree {
    pub fn new(root_label: &str, components: Vec<(Key, Status)>) -> Self {
        let mut nodes = vec![Node {
            label: root_label.to_string(),
            kind: NodeKind::Root,
            depth: 0,
            parent: None,
            children: Vec::new(),
            expanded: true,
            checked: false,
        }];
        let mut by_type: BTreeMap<String, Vec<(Key, Status)>> = BTreeMap::new();
        for (key, status) in components {
            by_type.entry(key.0.clone()).or_default().push((key, status));
        }
        for (type_name, members) in by_type {
            let type_index = nodes.len();
            nodes.push(Node {
                label: type_name,
                kind: NodeKind::Type,
                depth: 1,
                parent: Some(0),
                children: Vec::new(),
                expanded: false,
                checked: false,
            });
            nodes[0].children.push(type_index);
            for (key, status) in members {
                let index = nodes.len();
                nodes.push(Node {
                    label: key.1.clone(),
                    kind: NodeKind::Component { key, status },
                    depth: 2,
                    parent: Some(type_index),
                    children: Vec::new(),
                    expanded: false,
                    checked: false,
                });
                nodes[type_index].children.push(index);
            }
        }
        Self { nodes }
    }

    fn visible_leaves(&self, index: usize, filters: &Filters, out: &mut Vec<usize>) {
        match &self.nodes[index].kind {
            NodeKind::Component { status, .. } => {
                if filters.allows(*status) {
                    out.push(index);
                }
            }
            _ => {
                for child in &self.nodes[index].children {
                    self.visible_leaves(*child, filters, out);
                }
            }
        }
    }

    fn leaves(&self, index: usize, filters: &Filters) -> Vec<usize> {
        let mut out = Vec::new();
        self.visible_leaves(index, filters, &mut out);
        out
    }

    pub fn rows(&self, filters: &Filters) -> Vec<usize> {
        let mut rows = vec![0];
        if self.nodes[0].expanded {
            for type_index in &self.nodes[0].children {
                if self.leaves(*type_index, filters).is_empty() {
                    continue;
                }
                rows.push(*type_index);
                if self.nodes[*type_index].expanded {
                    for leaf in self.leaves(*type_index, filters) {
                        rows.push(leaf);
                    }
                }
            }
        }
        rows
    }

    pub fn check_state(&self, index: usize, filters: &Filters) -> Check {
        let leaves = self.leaves(index, filters);
        let checked = leaves.iter().filter(|leaf| self.nodes[**leaf].checked).count();
        if checked == 0 {
            Check::None
        } else if checked == leaves.len() {
            Check::All
        } else {
            Check::Some
        }
    }

    pub fn toggle(&mut self, index: usize, filters: &Filters) {
        let checked = self.check_state(index, filters) != Check::All;
        for leaf in self.leaves(index, filters) {
            self.nodes[leaf].checked = checked;
        }
    }

    pub fn set_all(&mut self, checked: bool, filters: &Filters) {
        for leaf in self.leaves(0, filters) {
            self.nodes[leaf].checked = checked;
        }
    }

    pub fn clear_all(&mut self) {
        for node in &mut self.nodes {
            node.checked = false;
        }
    }

    pub fn check_where(&mut self, predicate: impl Fn(&Key, Status) -> bool) {
        for node in &mut self.nodes {
            if let NodeKind::Component { key, status } = &node.kind {
                node.checked = predicate(key, *status);
            }
        }
    }

    pub fn reveal_checked(&self, filters: &mut Filters) {
        for node in self.nodes.iter().filter(|node| node.checked) {
            if let NodeKind::Component { status, .. } = &node.kind {
                match status {
                    Status::LocalOnly => filters.local_only = true,
                    Status::Both => filters.both = true,
                    Status::ServerOnly => filters.server_only = true,
                }
            }
        }
    }

    pub fn toggle_expanded(&mut self, index: usize) {
        self.nodes[index].expanded = !self.nodes[index].expanded;
    }

    pub fn set_expanded_all(&mut self, expanded: bool) {
        for node in &mut self.nodes {
            if !matches!(node.kind, NodeKind::Component { .. }) {
                node.expanded = expanded;
            }
        }
        self.nodes[0].expanded = true;
    }

    pub fn selected(&self, filters: &Filters) -> Vec<Key> {
        self.leaves(0, filters)
            .into_iter()
            .filter(|leaf| self.nodes[*leaf].checked)
            .filter_map(|leaf| match &self.nodes[leaf].kind {
                NodeKind::Component { key, .. } => Some(key.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn count(&self, filters: &Filters) -> usize {
        self.leaves(0, filters).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(type_name: &str, name: &str) -> Key {
        (type_name.to_string(), name.to_string())
    }

    fn sample() -> Tree {
        let local = vec![key("ApexClass", "A"), key("ApexClass", "B"), key("Flow", "F")];
        let server = vec![key("ApexClass", "B"), key("ApexClass", "C"), key("Layout", "L")];
        Tree::new("proj", classify(&local, &server))
    }

    const ALL: Filters = Filters { local_only: true, both: true, server_only: true };

    #[test]
    fn join_assigns_status() {
        let joined = classify(&[key("T", "a"), key("T", "b")], &[key("T", "b"), key("T", "c")]);
        let statuses: Vec<Status> = joined.iter().map(|(_, status)| *status).collect();
        assert_eq!(statuses, [Status::LocalOnly, Status::Both, Status::ServerOnly]);
    }

    #[test]
    fn checked_local_only_components_turn_their_filter_on() {
        let mut tree = sample();
        tree.check_where(|key, _| key.1 == "A");
        let mut filters = Filters { local_only: false, both: true, server_only: true };
        tree.reveal_checked(&mut filters);
        assert!(filters.local_only);
        assert_eq!(tree.selected(&filters), [key("ApexClass", "A")]);
    }

    #[test]
    fn filters_hide_rows_and_empty_folders() {
        let mut tree = sample();
        tree.set_expanded_all(true);
        assert_eq!(tree.rows(&ALL).len(), 1 + 3 + 5);
        let local = Filters { local_only: true, both: false, server_only: false };
        let labels: Vec<_> = tree.rows(&local).iter().map(|i| tree.nodes[*i].label.clone()).collect();
        assert_eq!(labels, ["proj", "ApexClass", "A", "Flow", "F"]);
    }

    #[test]
    fn tri_state_follows_leaves() {
        let mut tree = sample();
        let apex = 1;
        assert_eq!(tree.check_state(apex, &ALL), Check::None);
        tree.toggle(2, &ALL);
        assert_eq!(tree.check_state(apex, &ALL), Check::Some);
        assert_eq!(tree.check_state(0, &ALL), Check::Some);
        tree.toggle(apex, &ALL);
        assert_eq!(tree.check_state(apex, &ALL), Check::All);
        tree.toggle(apex, &ALL);
        assert_eq!(tree.check_state(apex, &ALL), Check::None);
    }

    #[test]
    fn select_all_only_touches_visible_leaves() {
        let mut tree = sample();
        let local = Filters { local_only: true, both: false, server_only: false };
        tree.set_all(true, &local);
        let selected = tree.selected(&ALL);
        assert_eq!(selected, [key("ApexClass", "A"), key("Flow", "F")]);
        tree.set_all(false, &local);
        assert!(tree.selected(&ALL).is_empty());
    }

    #[test]
    fn collapsed_folder_hides_children() {
        let tree = sample();
        assert_eq!(tree.rows(&ALL).len(), 4);
    }
}
