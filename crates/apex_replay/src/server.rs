//! Debug Adapter Protocol server that steps through a parsed Apex log.

use crate::{Breakpoint, Frame, Replay, Variable};
use serde_json::{Value, json};
use std::collections::HashMap;

const THREAD_ID: u64 = 1;
const TRIGGER_PREFIX: &str = "__sfdc_trigger/";

/// The key that ties every typeref of one source file together: `Outer$Inner` and `ns/Outer` map to `Outer`.
pub fn file_key(typeref: &str) -> String {
    if typeref.starts_with(TRIGGER_PREFIX) {
        return typeref.to_string();
    }
    let name = typeref.rsplit('/').next().unwrap_or(typeref);
    name.split('$').next().unwrap_or(name).to_string()
}

fn path_key(path: &str) -> Option<String> {
    let file = std::path::Path::new(path);
    let stem = file.file_stem()?.to_str()?;
    match file.extension()?.to_str()? {
        "trigger" => Some(format!("{TRIGGER_PREFIX}{stem}")),
        _ => Some(stem.to_string()),
    }
}

fn frame_name(frame: &Frame) -> String {
    if frame.typeref.starts_with(TRIGGER_PREFIX) {
        return frame.method.clone();
    }
    format!(
        "{}.{}",
        frame.typeref.replace(['$', '/'], "."),
        frame.method
    )
}

#[derive(Default)]
pub struct Server {
    sequence: u64,
    replay: Option<Replay>,
    position: Option<usize>,
    stop_on_entry: bool,
    breakpoints: HashMap<String, Vec<u32>>,
    sources: HashMap<String, String>,
    references: Vec<Vec<Variable>>,
}

impl Server {
    /// Handles one request and returns the response followed by the events it caused.
    pub fn handle(&mut self, request: &Value) -> Vec<Value> {
        let command = request["command"].as_str().unwrap_or_default();
        let arguments = &request["arguments"];
        let mut events = Vec::new();
        let outcome = match command {
            "initialize" => Ok(json!({"supportsConfigurationDoneRequest": true})),
            "launch" => self.launch(arguments, &mut events),
            "setBreakpoints" => Ok(self.set_breakpoints(arguments)),
            "configurationDone" => {
                self.configuration_done(&mut events);
                Ok(Value::Null)
            }
            "threads" => Ok(json!({"threads": [{"id": THREAD_ID, "name": "Apex test"}]})),
            "stackTrace" => Ok(self.stack_trace()),
            "scopes" => Ok(self.scopes(arguments)),
            "variables" => Ok(self.variables(arguments)),
            "continue" => {
                self.advance(&mut events, "breakpoint", |replay, from, breakpoints| {
                    replay.continue_to(from, breakpoints)
                });
                Ok(json!({"allThreadsContinued": true}))
            }
            "next" => self.step(&mut events, Replay::step_over),
            "stepIn" => self.step(&mut events, Replay::step_into),
            "stepOut" => self.step(&mut events, Replay::step_out),
            "disconnect" => Ok(Value::Null),
            other => Err(format!("Unsupported request: {other}")),
        };
        let response = match outcome {
            Ok(body) => json!({"type": "response", "success": true, "body": body}),
            Err(message) => json!({"type": "response", "success": false, "message": message}),
        };
        let mut response = response;
        response["request_seq"] = request["seq"].clone();
        response["command"] = json!(command);
        let mut messages = vec![response];
        messages.extend(events);
        for message in &mut messages {
            self.sequence += 1;
            message["seq"] = json!(self.sequence);
        }
        messages
    }

    fn launch(&mut self, arguments: &Value, events: &mut Vec<Value>) -> Result<Value, String> {
        let path = arguments["logFile"]
            .as_str()
            .ok_or("launch needs a logFile")?;
        let log = std::fs::read_to_string(path)
            .map_err(|error| format!("Cannot read the log {path}: {error}"))?;
        let replay = Replay::parse(&log);
        if !replay.variables_available {
            events.push(json!({
                "type": "event",
                "event": "output",
                "body": {
                    "category": "important",
                    "output": "The log was not written at APEX_CODE=FINEST: variables are missing.\n"
                }
            }));
        }
        self.replay = Some(replay);
        self.stop_on_entry = arguments["stopOnEntry"].as_bool().unwrap_or(false);
        if let Some(sources) = arguments["sources"].as_object() {
            for (key, path) in sources {
                if let Some(path) = path.as_str() {
                    self.sources.insert(key.clone(), path.to_string());
                }
            }
        }
        events.push(json!({"type": "event", "event": "initialized"}));
        Ok(Value::Null)
    }

    fn typerefs_in(&self, key: &str) -> Vec<&str> {
        let Some(replay) = &self.replay else {
            return Vec::new();
        };
        let mut typerefs: Vec<&str> = Vec::new();
        for step in &replay.steps {
            if file_key(&step.typeref) == key && !typerefs.contains(&step.typeref.as_str()) {
                typerefs.push(&step.typeref);
            }
        }
        typerefs
    }

    fn set_breakpoints(&mut self, arguments: &Value) -> Value {
        let path = arguments["source"]["path"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let lines: Vec<u32> = arguments["breakpoints"]
            .as_array()
            .map(|requested| {
                requested
                    .iter()
                    .filter_map(|b| b["line"].as_u64())
                    .filter_map(|l| u32::try_from(l).ok())
                    .collect()
            })
            .unwrap_or_default();
        let key = path_key(&path);
        let executable: Vec<u32> = match (&self.replay, &key) {
            (Some(replay), Some(key)) => self
                .typerefs_in(key)
                .into_iter()
                .flat_map(|typeref| replay.breakpoint_lines(typeref))
                .collect(),
            _ => Vec::new(),
        };
        let breakpoints: Vec<Value> = lines
            .iter()
            .map(|line| json!({"verified": executable.contains(line), "line": line}))
            .collect();
        if let Some(key) = key {
            self.sources.entry(key).or_insert(path.clone());
        }
        self.breakpoints.insert(path, lines);
        json!({"breakpoints": breakpoints})
    }

    fn engine_breakpoints(&self) -> Vec<Breakpoint> {
        let mut breakpoints = Vec::new();
        for (path, lines) in &self.breakpoints {
            let Some(key) = path_key(path) else { continue };
            for typeref in self.typerefs_in(&key) {
                for line in lines {
                    breakpoints.push(Breakpoint {
                        typeref: typeref.to_string(),
                        line: *line,
                    });
                }
            }
        }
        breakpoints
    }

    fn configuration_done(&mut self, events: &mut Vec<Value>) {
        let Some(replay) = &self.replay else { return };
        if replay.steps.is_empty() {
            events.push(json!({"type": "event", "event": "terminated"}));
        } else if self.stop_on_entry {
            self.stop(0, "entry", events);
        } else {
            self.advance_from_start(events);
        }
    }

    fn advance_from_start(&mut self, events: &mut Vec<Value>) {
        let breakpoints = self.engine_breakpoints();
        let first = self.replay.as_ref().and_then(|replay| {
            let start = replay.steps.first()?;
            let at_start = Breakpoint {
                typeref: start.typeref.clone(),
                line: start.line,
            };
            if breakpoints.contains(&at_start) {
                Some(0)
            } else {
                replay.continue_to(0, &breakpoints)
            }
        });
        match first {
            Some(index) => self.stop(index, "breakpoint", events),
            None => events.push(json!({"type": "event", "event": "terminated"})),
        }
    }

    fn stop(&mut self, index: usize, reason: &str, events: &mut Vec<Value>) {
        self.position = Some(index);
        self.references.clear();
        events.push(json!({
            "type": "event",
            "event": "stopped",
            "body": {"reason": reason, "threadId": THREAD_ID, "allThreadsStopped": true}
        }));
    }

    fn advance(
        &mut self,
        events: &mut Vec<Value>,
        reason: &str,
        target: impl Fn(&Replay, usize, &[Breakpoint]) -> Option<usize>,
    ) {
        let breakpoints = self.engine_breakpoints();
        let next = match (&self.replay, self.position) {
            (Some(replay), Some(position)) => target(replay, position, &breakpoints),
            _ => None,
        };
        match next {
            Some(index) => self.stop(index, reason, events),
            None => {
                self.position = None;
                events.push(json!({"type": "event", "event": "terminated"}));
            }
        }
    }

    fn step(
        &mut self,
        events: &mut Vec<Value>,
        movement: fn(&Replay, usize) -> Option<usize>,
    ) -> Result<Value, String> {
        self.advance(events, "step", |replay, from, _| movement(replay, from));
        Ok(Value::Null)
    }

    fn current_frames(&self) -> &[Frame] {
        match (&self.replay, self.position) {
            (Some(replay), Some(position)) => replay
                .steps
                .get(position)
                .map_or(&[], |step| step.stack.as_slice()),
            _ => &[],
        }
    }

    fn stack_trace(&self) -> Value {
        let frames: Vec<Value> = self
            .current_frames()
            .iter()
            .enumerate()
            .map(|(id, frame)| {
                let mut entry =
                    json!({"id": id, "name": frame_name(frame), "line": frame.line, "column": 1});
                if let Some(path) = self.sources.get(&file_key(&frame.typeref)) {
                    entry["source"] = json!({"path": path});
                }
                entry
            })
            .collect();
        json!({"stackFrames": frames, "totalFrames": frames.len()})
    }

    fn reference_for(&mut self, variables: Vec<Variable>) -> usize {
        self.references.push(variables);
        self.references.len()
    }

    fn scopes(&mut self, arguments: &Value) -> Value {
        let variables = arguments["frameId"]
            .as_u64()
            .and_then(|id| self.current_frames().get(usize::try_from(id).ok()?))
            .map(|frame| frame.variables.clone())
            .unwrap_or_default();
        let reference = self.reference_for(variables);
        json!({"scopes": [{"name": "Locals", "variablesReference": reference, "expensive": false}]})
    }

    fn variables(&mut self, arguments: &Value) -> Value {
        let variables = arguments["variablesReference"]
            .as_u64()
            .and_then(|reference| {
                self.references
                    .get(usize::try_from(reference).ok()?.checked_sub(1)?)
            })
            .cloned()
            .unwrap_or_default();
        let entries: Vec<Value> = variables
            .into_iter()
            .map(|variable| {
                let reference = if variable.children.is_empty() {
                    0
                } else {
                    self.reference_for(variable.children)
                };
                json!({
                    "name": variable.name,
                    "value": variable.value,
                    "type": variable.type_name,
                    "variablesReference": reference
                })
            })
            .collect();
        json!({"variables": entries})
    }
}
