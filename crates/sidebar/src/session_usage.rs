use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::SystemTime;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct UsageLimit {
    pub name: String,
    pub used_percent: f32,
    pub resets_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct UsageReport {
    limits: Vec<UsageLimit>,
}

pub fn configured_command() -> Option<String> {
    let path = util::paths::home_dir().join(".config/zed/settings.json");
    let settings: serde_json_lenient::Value =
        serde_json_lenient::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    settings
        .pointer("/agent/ai_usage/command")?
        .as_str()
        .filter(|command| !command.trim().is_empty())
        .map(str::to_string)
}

pub fn run_command(command: &str) -> Option<Vec<UsageLimit>> {
    let output = Command::new("sh").arg("-c").arg(command).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let report: UsageReport = serde_json::from_slice(&output.stdout).ok()?;
    Some(report.limits)
}

pub fn format_reset(resets_at: DateTime<Utc>) -> String {
    let minutes = (resets_at - Utc::now()).num_minutes().max(0);
    match minutes {
        0..=59 => format!("resets in {minutes}m"),
        60..=1439 => format!("resets in {}h {}m", minutes / 60, minutes % 60),
        _ => format!("resets in {}d {}h", minutes / 1440, minutes % 1440 / 60),
    }
}

pub type SessionCosts = HashMap<String, (SystemTime, u64, f64)>;

fn sessions_dir() -> PathBuf {
    util::paths::home_dir().join(".prime/agent/sessions")
}

/// Sums `message.usage.cost.total` over the session's JSONL records. A session file may be
/// several MB, so lines are filtered by substring before they are parsed.
fn session_cost(path: &std::path::Path) -> Option<f64> {
    let content = std::fs::read_to_string(path).ok()?;
    Some(
        content
            .lines()
            .filter(|line| line.contains("\"cost\":{") && line.contains("\"type\":\"message\""))
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter_map(|record| record.pointer("/message/usage/cost/total")?.as_f64())
            .sum(),
    )
}

/// Returns the entries for `session_ids` whose file changed since `known`.
pub fn scan_session_costs(session_ids: Vec<String>, known: SessionCosts) -> SessionCosts {
    let dir = sessions_dir();
    session_ids
        .into_iter()
        .filter_map(|id| {
            let path = dir.join(format!("{id}.jsonl"));
            let metadata = std::fs::metadata(&path).ok()?;
            let (modified, size) = (metadata.modified().ok()?, metadata.len());
            if known
                .get(&id)
                .is_some_and(|(m, s, _)| *m == modified && *s == size)
            {
                return None;
            }
            Some((id, (modified, size, session_cost(&path)?)))
        })
        .collect()
}
