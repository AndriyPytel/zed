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
    let mut envelope: Value = serde_json::from_slice(stdout).map_err(|_| {
        anyhow!(
            "sf returned no JSON: {}",
            stderr.lines().next().unwrap_or("empty output")
        )
    })?;
    if envelope["status"].as_i64().unwrap_or(1) != 0 {
        let message = envelope["message"].as_str().unwrap_or("sf command failed");
        return Err(anyhow!("{message}"));
    }
    Ok(envelope["result"].take())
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
}
