//! Replays one Apex debug log as an ordered list of steps.

pub mod server;

#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    pub name: String,
    pub type_name: String,
    pub value: String,
    pub children: Vec<Variable>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub typeref: String,
    pub method: String,
    pub line: u32,
    pub variables: Vec<Variable>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub typeref: String,
    pub line: u32,
    pub stack: Vec<Frame>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Breakpoint {
    pub typeref: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Replay {
    pub steps: Vec<Step>,
    pub variables_available: bool,
}

impl Replay {
    pub fn parse(log: &str) -> Self {
        let variables_available = log
            .lines()
            .next()
            .filter(|header| !header.contains('|'))
            .and_then(|header| {
                header
                    .split(';')
                    .find_map(|entry| entry.split_once("APEX_CODE,"))
            })
            .is_none_or(|(_, level)| level.trim() == "FINEST");

        let mut parser = Parser {
            variables_available,
            ..Parser::default()
        };
        for line in log.lines() {
            parser.handle(line);
        }
        Self {
            steps: parser.steps,
            variables_available,
        }
    }

    pub fn step_into(&self, from: usize) -> Option<usize> {
        (from + 1 < self.steps.len()).then_some(from + 1)
    }

    pub fn step_over(&self, from: usize) -> Option<usize> {
        let depth = self.depth(from)?;
        self.next_matching(from, |step| step.stack.len() <= depth)
    }

    pub fn step_out(&self, from: usize) -> Option<usize> {
        let depth = self.depth(from)?;
        self.next_matching(from, |step| step.stack.len() < depth)
    }

    pub fn continue_to(&self, from: usize, breakpoints: &[Breakpoint]) -> Option<usize> {
        self.next_matching(from, |step| {
            breakpoints.iter().any(|breakpoint| {
                breakpoint.typeref == step.typeref && breakpoint.line == step.line
            })
        })
    }

    pub fn breakpoint_lines(&self, typeref: &str) -> Vec<u32> {
        let mut lines: Vec<u32> = self
            .steps
            .iter()
            .filter(|step| step.typeref == typeref)
            .map(|step| step.line)
            .collect();
        lines.sort_unstable();
        lines.dedup();
        lines
    }

    fn depth(&self, index: usize) -> Option<usize> {
        self.steps.get(index).map(|step| step.stack.len())
    }

    fn next_matching(&self, from: usize, matches: impl Fn(&Step) -> bool) -> Option<usize> {
        let start = from.checked_add(1)?;
        self.steps
            .iter()
            .enumerate()
            .skip(start)
            .find(|(_, step)| matches(step))
            .map(|(index, _)| index)
    }
}

#[derive(Default)]
struct Parser {
    variables_available: bool,
    steps: Vec<Step>,
    stack: Vec<Frame>,
    unit_bases: Vec<usize>,
}

impl Parser {
    fn handle(&mut self, line: &str) {
        let mut fields = line.split('|');
        let Some(prefix) = fields.next() else { return };
        if !(prefix.ends_with(')') && prefix.contains(" (")) {
            return;
        }
        let Some(event) = fields.next() else { return };
        let fields: Vec<&str> = fields.collect();
        let field = |index: usize| fields.get(index).copied();
        match event {
            "CODE_UNIT_STARTED" => {
                let name = field(2).unwrap_or_default();
                let (typeref, method) = match field(3) {
                    Some(trigger) if trigger.starts_with("__sfdc_trigger/") => {
                        (trigger.to_string(), name.to_string())
                    }
                    _ => split_qualified_name(name),
                };
                self.unit_bases.push(self.stack.len());
                self.push_frame(typeref, method);
            }
            "CODE_UNIT_FINISHED" => {
                if let Some(base) = self.unit_bases.pop() {
                    self.stack.truncate(base);
                }
            }
            "METHOD_ENTRY" => {
                self.set_caller_line(field(0));
                let (typeref, method) = split_qualified_name(field(2).unwrap_or_default());
                self.push_frame(typeref, method);
            }
            "CONSTRUCTOR_ENTRY" => {
                self.set_caller_line(field(0));
                let class_path: Vec<&str> = field(3).unwrap_or_default().split('.').collect();
                self.push_frame(
                    class_typeref(&class_path),
                    field(2).unwrap_or("<init>()").to_string(),
                );
            }
            "METHOD_EXIT" | "CONSTRUCTOR_EXIT" => {
                let base = self.unit_bases.last().map_or(0, |base| base + 1);
                if self.stack.len() > base {
                    self.stack.pop();
                }
            }
            "STATEMENT_EXECUTE" => {
                let Some(number) = field(0).and_then(parse_line_number) else {
                    return;
                };
                let Some(top) = self.stack.last_mut() else {
                    return;
                };
                top.line = number;
                let typeref = top.typeref.clone();
                self.steps.push(Step {
                    typeref,
                    line: number,
                    stack: self.stack.iter().rev().cloned().collect(),
                });
            }
            "VARIABLE_SCOPE_BEGIN" if self.variables_available => {
                if let (Some(name), Some(top)) = (field(1), self.stack.last_mut()) {
                    let variable = Variable {
                        name: name.to_string(),
                        type_name: field(2).unwrap_or_default().to_string(),
                        value: String::new(),
                        children: Vec::new(),
                    };
                    upsert(&mut top.variables, variable);
                }
            }
            "VARIABLE_ASSIGNMENT" if self.variables_available => {
                let (Some(name), Some(top)) = (field(1), self.stack.last_mut()) else {
                    return;
                };
                let mut value_parts = fields.get(2..).unwrap_or_default();
                if value_parts.len() > 1
                    && value_parts
                        .last()
                        .is_some_and(|last| last.starts_with("0x"))
                {
                    value_parts = &value_parts[..value_parts.len() - 1];
                }
                let value = value_parts.join("|");
                match name.strip_prefix("this.") {
                    Some(field_name) => {
                        if let Some(this) = top.variables.iter_mut().find(|v| v.name == "this") {
                            upsert(&mut this.children, new_variable(field_name, "", value));
                        }
                    }
                    None => {
                        let type_name = top
                            .variables
                            .iter()
                            .find(|v| v.name == name)
                            .map(|v| v.type_name.clone())
                            .unwrap_or_default();
                        upsert(&mut top.variables, new_variable(name, &type_name, value));
                    }
                }
            }
            _ => {}
        }
    }

    fn set_caller_line(&mut self, line_field: Option<&str>) {
        if let (Some(number), Some(top)) = (
            line_field.and_then(parse_line_number),
            self.stack.last_mut(),
        ) {
            top.line = number;
        }
    }

    fn push_frame(&mut self, typeref: String, method: String) {
        self.stack.push(Frame {
            typeref,
            method,
            line: 0,
            variables: Vec::new(),
        });
    }
}

fn parse_line_number(field: &str) -> Option<u32> {
    field.strip_prefix('[')?.strip_suffix(']')?.parse().ok()
}

// The log prints `Outer.Inner` and `ns.Outer.Inner` with dots; two segments are read as an
// inner class because a namespaced top-level class looks identical.
fn class_typeref(segments: &[&str]) -> String {
    match segments {
        [] => String::new(),
        [class] => (*class).to_string(),
        [outer, inner @ ..] if segments.len() == 2 => format!("{outer}${}", inner.join("$")),
        [namespace, rest @ ..] => format!("{namespace}/{}", rest.join("$")),
    }
}

fn split_qualified_name(name: &str) -> (String, String) {
    let head = name.split('(').next().unwrap_or(name);
    let mut segments: Vec<&str> = head.split('.').collect();
    let method_name = segments.pop().unwrap_or_default();
    if segments.is_empty() {
        return (head.to_string(), name.to_string());
    }
    let method = format!("{method_name}{}", &name[head.len()..]);
    (class_typeref(&segments), method)
}

fn upsert(variables: &mut Vec<Variable>, variable: Variable) {
    match variables
        .iter_mut()
        .find(|existing| existing.name == variable.name)
    {
        Some(existing) => *existing = variable,
        None => variables.push(variable),
    }
}

fn new_variable(name: &str, type_name: &str, value: String) -> Variable {
    let children = serde_json::from_str(&value)
        .map(children_of)
        .unwrap_or_default();
    Variable {
        name: name.to_string(),
        type_name: type_name.to_string(),
        value,
        children,
    }
}

fn children_of(value: serde_json::Value) -> Vec<Variable> {
    use serde_json::Value;
    let entries: Vec<(String, Value)> = match value {
        Value::Object(map) => map.into_iter().collect(),
        Value::Array(items) => items
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => return Vec::new(),
    };
    entries
        .into_iter()
        .map(|(name, value)| {
            let children = children_of(value.clone());
            Variable {
                name,
                type_name: String::new(),
                value: value.to_string(),
                children,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASS_RUN: &str = include_str!("../tests/fixtures/fsl_playground_class_run.log");
    const EDGE_CASES: &str = include_str!("../tests/fixtures/edge_cases.log");

    fn unit_steps<'a>(replay: &'a Replay, method: &str) -> Vec<&'a Step> {
        replay
            .steps
            .iter()
            .filter(|step| {
                step.stack
                    .first()
                    .is_some_and(|frame| frame.method == method)
            })
            .collect()
    }

    fn variable<'a>(frame: &'a Frame, name: &str) -> Option<&'a Variable> {
        frame
            .variables
            .iter()
            .find(|variable| variable.name == name)
    }

    fn index_of(replay: &Replay, typeref: &str, line: u32, occurrence: usize) -> usize {
        replay
            .steps
            .iter()
            .enumerate()
            .filter(|(_, step)| step.typeref == typeref && step.line == line)
            .nth(occurrence)
            .map(|(index, _)| index)
            .expect("step exists")
    }

    #[test]
    fn test_method_lines_equal_statement_execute_lines() {
        let replay = Replay::parse(CLASS_RUN);
        let lines: Vec<u32> = unit_steps(&replay, "queriesAccounts()")
            .iter()
            .map(|step| step.line)
            .collect();
        assert_eq!(lines, vec![4, 5, 6, 7]);
        let lines: Vec<u32> = unit_steps(&replay, "failsOnPurpose()")
            .iter()
            .map(|step| step.line)
            .collect();
        assert_eq!(lines, vec![11, 12]);
    }

    #[test]
    fn step_into_enters_callee_and_step_out_returns_to_caller() {
        let replay = Replay::parse(EDGE_CASES);
        let call = index_of(&replay, "Demo", 7, 0);
        let inside = replay.step_into(call).expect("callee step");
        assert_eq!(
            replay.steps[inside].stack.len(),
            replay.steps[call].stack.len() + 1
        );
        let callee_stack = &replay.steps[inside].stack;
        assert_eq!(callee_stack[0].method, "helper(Integer)");
        assert_eq!(callee_stack[1].method, "run()");
        assert_eq!(callee_stack[1].line, 7);
        let back = replay.step_out(inside).expect("caller step");
        assert_eq!(
            replay.steps[back].stack.len(),
            replay.steps[call].stack.len()
        );
        assert_eq!(replay.steps[back].stack[0].method, "run()");
        assert_eq!(replay.steps[back].line, 8);
    }

    #[test]
    fn step_over_skips_the_callee() {
        let replay = Replay::parse(EDGE_CASES);
        let call = index_of(&replay, "Demo", 7, 0);
        let next = replay.step_over(call).expect("next step");
        assert_eq!(replay.steps[next].line, 8);
    }

    #[test]
    fn real_log_step_into_a_service_call() {
        let replay = Replay::parse(CLASS_RUN);
        let call = index_of(&replay, "ZedDemoLogTest", 7, 0);
        let inside = replay.step_into(call).expect("callee step");
        assert_eq!(
            replay.steps[inside].stack.len(),
            replay.steps[call].stack.len() + 1
        );
    }

    #[test]
    fn variable_assigned_earlier_is_visible_later() {
        let replay = Replay::parse(EDGE_CASES);
        let step = &replay.steps[index_of(&replay, "Demo", 5, 0)];
        let x = variable(&step.stack[0], "x").expect("x");
        assert_eq!((x.value.as_str(), x.type_name.as_str()), ("5", "Integer"));

        let replay = Replay::parse(CLASS_RUN);
        let step = &replay.steps[index_of(&replay, "ZedDemoService", 4, 0)];
        assert_eq!(
            variable(&step.stack[0], "total").map(|v| v.value.as_str()),
            Some("5")
        );
        assert_eq!(
            variable(&step.stack[0], "a").map(|v| v.value.as_str()),
            Some("2")
        );
    }

    #[test]
    fn this_field_shows_latest_value() {
        let replay = Replay::parse(EDGE_CASES);
        let early = &replay.steps[index_of(&replay, "Demo", 4, 0)];
        let this = variable(&early.stack[0], "this").expect("this");
        assert_eq!(
            this.children
                .iter()
                .find(|c| c.name == "count")
                .map(|c| c.value.as_str()),
            Some("null")
        );
        let late = &replay.steps[index_of(&replay, "Demo", 7, 0)];
        let this = variable(&late.stack[0], "this").expect("this");
        assert_eq!(
            this.children
                .iter()
                .find(|c| c.name == "count")
                .map(|c| c.value.as_str()),
            Some("1")
        );
    }

    #[test]
    fn variables_live_in_their_own_frame() {
        let replay = Replay::parse(EDGE_CASES);
        let inside = &replay.steps[index_of(&replay, "Demo", 10, 0)];
        assert_eq!(
            variable(&inside.stack[0], "n").map(|v| v.value.as_str()),
            Some("5")
        );
        assert!(variable(&inside.stack[0], "x").is_none());
        assert_eq!(
            variable(&inside.stack[1], "x").map(|v| v.value.as_str()),
            Some("5")
        );
    }

    #[test]
    fn inner_class_steps_carry_outer_dollar_inner() {
        let replay = Replay::parse(CLASS_RUN);
        let lines: Vec<u32> = replay
            .steps
            .iter()
            .filter(|step| step.typeref == "ZedDemoService$Helper")
            .map(|step| step.line)
            .collect();
        assert_eq!(lines, vec![14, 15, 16]);
        assert_eq!(
            replay.breakpoint_lines("ZedDemoService$Helper"),
            vec![14, 15, 16]
        );
    }

    #[test]
    fn trigger_steps_carry_sfdc_trigger_typeref() {
        let replay = Replay::parse(EDGE_CASES);
        let lines: Vec<u32> = replay
            .steps
            .iter()
            .filter(|step| step.typeref == "__sfdc_trigger/AccountTrigger")
            .map(|step| step.line)
            .collect();
        assert_eq!(lines, vec![2, 3]);
        let step = &replay.steps[index_of(&replay, "__sfdc_trigger/AccountTrigger", 2, 0)];
        assert_eq!(step.stack.len(), 2);
        let after = &replay.steps[index_of(&replay, "Demo", 9, 0)];
        assert_eq!(after.stack.len(), 1);
    }

    #[test]
    fn exception_log_still_has_steps() {
        let replay = Replay::parse(CLASS_RUN);
        let last = unit_steps(&replay, "failsOnPurpose()")
            .last()
            .map(|step| step.line);
        assert_eq!(last, Some(12));
        let lines: Vec<u32> = unit_steps(&replay, "innerHelperWorks()")
            .iter()
            .map(|s| s.line)
            .collect();
        assert_eq!(lines, vec![16, 17]);
    }

    #[test]
    fn continue_to_stops_at_the_next_breakpoint() {
        let replay = Replay::parse(EDGE_CASES);
        let start = index_of(&replay, "Demo", 4, 0);
        let breakpoints = [Breakpoint {
            typeref: "Demo".into(),
            line: 10,
        }];
        let stop = replay.continue_to(start, &breakpoints).expect("stop");
        assert_eq!(
            (replay.steps[stop].typeref.as_str(), replay.steps[stop].line),
            ("Demo", 10)
        );
        assert_eq!(replay.continue_to(stop, &breakpoints), None);
    }

    #[test]
    fn breakpoint_lines_are_executed_lines() {
        let replay = Replay::parse(EDGE_CASES);
        assert_eq!(
            replay.breakpoint_lines("Demo"),
            vec![4, 5, 6, 7, 8, 9, 10, 11]
        );
        assert!(replay.breakpoint_lines("Missing").is_empty());
    }

    #[test]
    fn debug_level_log_has_steps_but_no_variables() {
        let log = CLASS_RUN.replace("APEX_CODE,FINEST", "APEX_CODE,DEBUG");
        let replay = Replay::parse(&log);
        assert!(!replay.variables_available);
        assert!(!replay.steps.is_empty());
        assert!(
            replay
                .steps
                .iter()
                .all(|step| step.stack.iter().all(|frame| frame.variables.is_empty()))
        );
        assert!(replay.steps.iter().any(|step| step.stack.len() > 1));
        assert!(Replay::parse(CLASS_RUN).variables_available);
    }

    #[test]
    fn garbage_lines_do_not_fail_parsing() {
        let replay = Replay::parse(EDGE_CASES);
        assert_eq!(replay.breakpoint_lines("Demo").len(), 8);
        assert!(Replay::parse("not a log\n\n|||\n").steps.is_empty());
    }
}
