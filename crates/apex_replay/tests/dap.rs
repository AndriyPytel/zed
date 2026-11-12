use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const EDGE_CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/edge_cases.log");
const CLASS_RUN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/fsl_playground_class_run.log"
);
const DEMO: &str = "/ws/classes/Demo.cls";

struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    seq: u64,
    events: Vec<Value>,
}

impl Client {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_apex_replay_dap"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("adapter starts");
        let input = child.stdin.take().expect("stdin");
        let output = BufReader::new(child.stdout.take().expect("stdout"));
        Self {
            child,
            input,
            output,
            seq: 0,
            events: Vec::new(),
        }
    }

    fn read(&mut self) -> Option<Value> {
        let mut length = 0;
        loop {
            let mut header = String::new();
            if self.output.read_line(&mut header).ok()? == 0 {
                return None;
            }
            let header = header.trim();
            if header.is_empty() {
                break;
            }
            if let Some(value) = header.strip_prefix("Content-Length: ") {
                length = value.parse().ok()?;
            }
        }
        let mut body = vec![0; length];
        self.output.read_exact(&mut body).ok()?;
        serde_json::from_slice(&body).ok()
    }

    fn send(&mut self, command: &str, arguments: Value) -> Value {
        self.seq += 1;
        let request =
            json!({"seq": self.seq, "type": "request", "command": command, "arguments": arguments});
        let body = request.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("write");
        self.input.flush().expect("flush");
        loop {
            let message = self.read().expect("adapter replies");
            if message["type"] == "response" {
                assert_eq!(message["request_seq"], self.seq);
                return message;
            }
            self.events.push(message);
        }
    }

    fn event(&mut self, name: &str) -> Value {
        if let Some(position) = self.events.iter().position(|event| event["event"] == name) {
            return self.events.remove(position);
        }
        loop {
            let message = self.read().expect("adapter emits the event");
            if message["event"] == name {
                return message;
            }
            self.events.push(message);
        }
    }

    fn launch(&mut self, log: &str) {
        self.send("initialize", json!({"adapterID": "ApexReplay"}));
        let response = self.send("launch", json!({"request": "launch", "logFile": log}));
        assert_eq!(response["success"], true);
        self.event("initialized");
    }

    fn breakpoints(&mut self, path: &str, lines: &[u32]) -> Value {
        let breakpoints: Vec<Value> = lines.iter().map(|line| json!({"line": line})).collect();
        self.send(
            "setBreakpoints",
            json!({"source": {"path": path}, "breakpoints": breakpoints}),
        )
    }

    fn run_to_first_stop(&mut self) -> Value {
        self.send("configurationDone", json!({}));
        self.event("stopped")
    }

    fn top_frame(&mut self) -> Value {
        let response = self.send("stackTrace", json!({"threadId": 1}));
        response["body"]["stackFrames"][0].clone()
    }

    fn step(&mut self, command: &str) -> Value {
        self.send(command, json!({"threadId": 1}));
        self.event("stopped")
    }

    fn local(&mut self, frame: &Value, name: &str) -> Value {
        let scopes = self.send("scopes", json!({"frameId": frame["id"]}));
        let reference = scopes["body"]["scopes"][0]["variablesReference"].clone();
        let variables = self.send("variables", json!({"variablesReference": reference}));
        variables["body"]["variables"]
            .as_array()
            .and_then(|variables| variables.iter().find(|variable| variable["name"] == name))
            .cloned()
            .unwrap_or(Value::Null)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

#[test]
fn a_breakpoint_stops_the_session_on_its_line_with_locals() {
    let mut client = Client::start();
    client.launch(EDGE_CASES);
    let response = client.breakpoints(DEMO, &[10]);
    assert_eq!(response["body"]["breakpoints"][0]["verified"], true);
    let stopped = client.run_to_first_stop();
    assert_eq!(stopped["body"]["reason"], "breakpoint");
    assert_eq!(stopped["body"]["threadId"], 1);
    let frame = client.top_frame();
    assert_eq!(frame["name"], "Demo.helper(Integer)");
    assert_eq!(frame["line"], 10);
    assert_eq!(frame["source"]["path"], DEMO);
    let caller = &client.send("stackTrace", json!({"threadId": 1}))["body"]["stackFrames"][1];
    assert_eq!(
        (caller["name"].as_str(), caller["line"].as_u64()),
        (Some("Demo.run()"), Some(7))
    );
    let n = client.local(&frame, "n");
    assert_eq!(
        (n["value"].as_str(), n["type"].as_str()),
        (Some("5"), Some("Integer"))
    );
}

#[test]
fn a_line_the_test_did_not_execute_is_unverified_and_never_stops() {
    let mut client = Client::start();
    client.launch(EDGE_CASES);
    let response = client.breakpoints(DEMO, &[3, 99]);
    assert_eq!(response["body"]["breakpoints"][0]["verified"], false);
    assert_eq!(response["body"]["breakpoints"][1]["verified"], false);
    client.send("configurationDone", json!({}));
    client.event("terminated");
}

#[test]
fn step_over_in_and_out_move_as_the_log_executed() {
    let mut client = Client::start();
    client.launch(EDGE_CASES);
    client.breakpoints(DEMO, &[7]);
    client.run_to_first_stop();

    let stopped = client.step("stepIn");
    assert_eq!(stopped["body"]["reason"], "step");
    assert_eq!(client.top_frame()["name"], "Demo.helper(Integer)");

    client.step("stepOut");
    let frame = client.top_frame();
    assert_eq!(
        (frame["name"].as_str(), frame["line"].as_u64()),
        (Some("Demo.run()"), Some(8))
    );
}

#[test]
fn step_over_skips_the_callee() {
    let mut client = Client::start();
    client.launch(EDGE_CASES);
    client.breakpoints(DEMO, &[7]);
    client.run_to_first_stop();
    client.step("next");
    assert_eq!(client.top_frame()["line"], 8);
}

#[test]
fn continue_runs_to_the_log_end_and_terminates() {
    let mut client = Client::start();
    client.launch(EDGE_CASES);
    client.breakpoints(DEMO, &[10]);
    client.run_to_first_stop();
    client.send("continue", json!({"threadId": 1}));
    client.event("terminated");
}

#[test]
fn stop_on_entry_stops_on_the_first_statement() {
    let mut client = Client::start();
    client.send("initialize", json!({}));
    client.send(
        "launch",
        json!({"logFile": EDGE_CASES, "stopOnEntry": true}),
    );
    client.event("initialized");
    let stopped = client.run_to_first_stop();
    assert_eq!(stopped["body"]["reason"], "entry");
    assert_eq!(client.top_frame()["line"], 4);
}

#[test]
fn launch_sources_map_frames_to_files() {
    let mut client = Client::start();
    client.send("initialize", json!({}));
    client.send(
        "launch",
        json!({"logFile": CLASS_RUN, "stopOnEntry": true, "sources": {"ZedDemoLogTest": "/ws/ZedDemoLogTest.cls"}}),
    );
    client.event("initialized");
    client.run_to_first_stop();
    assert_eq!(
        client.top_frame()["source"]["path"],
        "/ws/ZedDemoLogTest.cls"
    );
}

#[test]
fn a_breakpoint_in_an_outer_class_file_matches_its_inner_class() {
    let mut client = Client::start();
    client.launch(CLASS_RUN);
    let response = client.breakpoints("/ws/ZedDemoService.cls", &[15]);
    assert_eq!(response["body"]["breakpoints"][0]["verified"], true);
    client.run_to_first_stop();
    assert_eq!(
        client.top_frame()["name"],
        "ZedDemoService.Helper.twice(Integer)"
    );
}

#[test]
fn a_log_below_finest_opens_with_a_message_and_no_variables() {
    let log = std::fs::read_to_string(EDGE_CASES)
        .expect("fixture")
        .replace("APEX_CODE,FINEST", "APEX_CODE,DEBUG");
    let path = std::env::temp_dir().join("apex_replay_dap_debug_level.log");
    std::fs::write(&path, log).expect("write");
    let mut client = Client::start();
    client.launch(path.to_str().expect("utf8 path"));
    let message = client.event("output");
    assert!(
        message["body"]["output"]
            .as_str()
            .unwrap_or_default()
            .contains("variables")
    );
    client.breakpoints(DEMO, &[10]);
    client.run_to_first_stop();
    let frame = client.top_frame();
    assert_eq!(client.local(&frame, "n"), Value::Null);
}

#[test]
fn a_missing_log_file_fails_the_launch_with_the_reason() {
    let mut client = Client::start();
    client.send("initialize", json!({}));
    let response = client.send("launch", json!({"logFile": "/no/such.log"}));
    assert_eq!(response["success"], false);
    assert!(
        response["message"]
            .as_str()
            .unwrap_or_default()
            .contains("/no/such.log")
    );
}

#[test]
fn a_trigger_file_breakpoint_stops_in_the_trigger() {
    let mut client = Client::start();
    client.launch(EDGE_CASES);
    let response = client.breakpoints("/ws/triggers/AccountTrigger.trigger", &[3]);
    assert_eq!(response["body"]["breakpoints"][0]["verified"], true);
    client.run_to_first_stop();
    let frame = client.top_frame();
    assert_eq!(frame["line"], 3);
    assert_eq!(
        frame["source"]["path"],
        "/ws/triggers/AccountTrigger.trigger"
    );
}

#[test]
#[ignore = "needs LIVE_LOG (a fresh ZedDemoLogTest FINEST log) and LIVE_SERVICE (path of ZedDemoService.cls)"]
fn a_real_org_log_stops_on_a_breakpoint_with_locals_and_steps() {
    let log = std::env::var("LIVE_LOG").expect("LIVE_LOG");
    let service = std::env::var("LIVE_SERVICE").expect("LIVE_SERVICE");
    let mut client = Client::start();
    client.launch(&log);
    let response = client.breakpoints(&service, &[4]);
    assert_eq!(response["body"]["breakpoints"][0]["verified"], true);
    let stopped = client.run_to_first_stop();
    assert_eq!(stopped["body"]["reason"], "breakpoint");
    let frame = client.top_frame();
    assert_eq!(frame["name"], "ZedDemoService.add(Integer, Integer)");
    assert_eq!(frame["line"], 4);
    assert_eq!(frame["source"]["path"], service.as_str());
    let total = client.local(&frame, "total");
    println!("total={total} a={} b={}", client.local(&frame, "a"), client.local(&frame, "b"));
    assert_eq!(total["type"], "Integer");
    assert!(total["value"].is_string());
    client.step("stepOut");
    let caller = client.top_frame();
    println!("after stepOut: {} line {}", caller["name"], caller["line"]);
    assert!(caller["name"].as_str().unwrap().starts_with("ZedDemoLogTest"));
    let stopped = client.step("stepIn");
    println!("stepIn: {} line {}", client.top_frame()["name"], client.top_frame()["line"]);
    assert_eq!(stopped["body"]["reason"], "step");
}
