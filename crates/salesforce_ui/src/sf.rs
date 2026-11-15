use anyhow::{Result, anyhow};
use serde_json::Value;
use std::path::Path;
use util::command::{Stdio, new_command};

pub fn sf_path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let existing = std::env::var("PATH").unwrap_or_default();
    format!("{home}/.local/bin:/opt/homebrew/bin:{existing}")
}

/// Runs `sf <args> --json` and returns the `result` of the CLI envelope. The CLI prints its
/// error envelope on stdout and exits non-zero, so stdout is parsed before the exit status.
/// `SF_TEMP_SHOW_SECRETS` stops `sf org display` from redacting the access token the SOAP call needs.
pub async fn run_sf(args: &[&str], cwd: &Path) -> Result<Value> {
    let (stdout, stderr) = sf_output(args, cwd).await?;
    parse_envelope(&stdout, &stderr)
}

/// Same as `run_sf` but returns the whole envelope, because a failed deploy carries its component results in `result`.
pub async fn run_sf_envelope(args: &[&str], cwd: &Path) -> Result<Value> {
    let (stdout, stderr) = sf_output(args, cwd).await?;
    serde_json::from_slice(&stdout).map_err(|_| {
        anyhow!("sf returned no JSON: {}", stderr.lines().next().unwrap_or("empty output"))
    })
}

async fn sf_output(args: &[&str], cwd: &Path) -> Result<(Vec<u8>, String)> {
    let output = new_command("sf")
        .args(args)
        .arg("--json")
        .env("PATH", sf_path())
        .env("SF_TEMP_SHOW_SECRETS", "true")
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| anyhow!("failed to start sf: {error}"))?;
    Ok((output.stdout, String::from_utf8_lossy(&output.stderr).into_owned()))
}

pub fn parse_envelope(stdout: &[u8], stderr: &str) -> Result<Value> {
    let mut envelope = read_envelope(stdout, stderr)?;
    if envelope["status"].as_i64().unwrap_or(1) != 0 {
        return Err(anyhow!("{}", envelope_failure(&envelope, stderr)));
    }
    Ok(envelope["result"].take())
}

/// `sf apex run test` exits with status 100 when tests fail and still prints the full result.
pub fn parse_test_envelope(stdout: &[u8], stderr: &str) -> Result<Value> {
    let mut envelope = read_envelope(stdout, stderr)?;
    let status = envelope["status"].as_i64().unwrap_or(1);
    if status != 0 && !envelope["result"]["tests"].is_array() {
        return Err(anyhow!("{}", envelope_failure(&envelope, stderr)));
    }
    Ok(envelope["result"].take())
}

pub fn envelope_failure(envelope: &Value, stderr: &str) -> String {
    let text = |value: &Value| value.as_str().filter(|text| !text.is_empty()).map(str::to_string);
    text(&envelope["message"])
        .or_else(|| text(&envelope["name"]))
        .or_else(|| stderr.lines().map(str::trim).find(|line| !line.is_empty()).map(str::to_string))
        .or_else(|| envelope["exitCode"].as_i64().map(|code| format!("sf exited with code {code}")))
        .unwrap_or_else(|| format!("sf exited with status {}", envelope["status"].as_i64().unwrap_or(1)))
}

fn read_envelope(stdout: &[u8], stderr: &str) -> Result<Value> {
    serde_json::from_slice(stdout)
        .map_err(|_| anyhow!("sf returned no JSON: {}", stderr.lines().next().unwrap_or("empty output")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_success_and_error() {
        let ok = parse_envelope(br#"{"status":0,"result":{"a":1}}"#, "").unwrap();
        assert_eq!(ok["a"], 1);
        let err = parse_envelope(br#"{"status":1,"message":"boom"}"#, "").unwrap_err();
        assert_eq!(err.to_string(), "boom");
        assert!(parse_envelope(b"", "no such file").is_err());
    }

    #[test]
    fn failure_text_falls_back_from_message_to_name_to_stderr_to_exit_code() {
        let text = |envelope: &str, stderr: &str| parse_envelope(envelope.as_bytes(), stderr).unwrap_err().to_string();
        assert_eq!(text(r#"{"status":1,"message":"boom","name":"Err"}"#, "warn"), "boom");
        assert_eq!(text(r#"{"status":1,"name":"UnexpectedError"}"#, "warn"), "UnexpectedError");
        assert_eq!(text(r#"{"status":1}"#, "\nexpired token\nmore"), "expired token");
        assert_eq!(text(r#"{"status":1,"exitCode":2}"#, ""), "sf exited with code 2");
        assert_eq!(text(r#"{"status":1}"#, ""), "sf exited with status 1");
    }

    #[test]
    fn test_envelope_keeps_the_result_of_a_run_with_failing_tests() {
        let envelope = br#"{"status":100,"result":{"tests":[{"Outcome":"Fail"}]}}"#;
        let result = parse_test_envelope(envelope, "").unwrap();
        assert_eq!(result["tests"][0]["Outcome"], "Fail");
        assert!(parse_envelope(envelope, "").is_err());
    }

    #[test]
    fn test_envelope_without_tests_is_an_error() {
        let error = parse_test_envelope(br#"{"status":100,"result":{"summary":{}}}"#, "").unwrap_err();
        assert_eq!(error.to_string(), "sf exited with status 100");
        assert_eq!(parse_test_envelope(br#"{"status":0,"result":{"a":1}}"#, "").unwrap()["a"], 1);
    }
}
