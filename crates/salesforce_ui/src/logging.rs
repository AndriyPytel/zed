use crate::apex_soap::{CATEGORIES, LEVELS};
use crate::levels::Levels;
use crate::sf::run_sf;
use anyhow::{Result, anyhow};
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use std::path::Path;

pub const LEVEL_FIELDS: [&str; CATEGORIES.len()] = [
    "ApexCode",
    "ApexProfiling",
    "Callout",
    "DataAccess",
    "Database",
    "Nba",
    "System",
    "Validation",
    "Visualforce",
    "Wave",
    "Workflow",
];

pub const LOG_TYPES: [(&str, &str); 4] = [
    ("DEVELOPER_LOG", "Developer log"),
    ("USER_DEBUG", "User debug"),
    ("CLASS_TRACING", "Class tracing"),
    ("PROFILING", "Profiling"),
];

pub const MAX_TRACE: Duration = Duration::hours(24);

pub fn log_type_label(log_type: &str) -> &str {
    LOG_TYPES
        .iter()
        .find(|(value, _)| *value == log_type)
        .map(|(_, label)| *label)
        .unwrap_or(log_type)
}

#[derive(Debug, Clone, PartialEq)]
pub struct DebugLevelRecord {
    pub id: String,
    pub name: String,
    pub levels: Levels,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraceFlagRecord {
    pub id: String,
    pub log_type: String,
    pub entity_id: String,
    pub entity_name: String,
    pub created_by: String,
    pub start: Option<DateTime<Utc>>,
    pub expiration: Option<DateTime<Utc>>,
    pub debug_level_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UserRecord {
    pub id: String,
    pub name: String,
    pub username: String,
}

pub struct LoggingData {
    pub levels: Vec<DebugLevelRecord>,
    pub flags: Vec<TraceFlagRecord>,
    pub users: Vec<UserRecord>,
}

const LEVELS_QUERY: &str = "SELECT Id, DeveloperName, ApexCode, ApexProfiling, Callout, DataAccess, \
Database, Nba, System, Validation, Visualforce, Wave, Workflow FROM DebugLevel ORDER BY DeveloperName";

const FLAGS_QUERY: &str = "SELECT Id, LogType, TracedEntityId, TracedEntity.Name, CreatedBy.Name, \
StartDate, CreatedDate, ExpirationDate, DebugLevelId FROM TraceFlag ORDER BY ExpirationDate DESC";

const USERS_QUERY: &str =
    "SELECT Id, Name, Username FROM User WHERE IsActive = true ORDER BY Name LIMIT 2000";

pub(crate) fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

pub(crate) fn records(result: &Value) -> &[Value] {
    result["records"].as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn parse_time(value: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_str(value.as_str()?, "%Y-%m-%dT%H:%M:%S%.3f%z")
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

pub fn format_time(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%dT%H:%M:%S.000Z").to_string()
}

pub fn parse_levels(result: &Value) -> Vec<DebugLevelRecord> {
    records(result)
        .iter()
        .map(|record| {
            let mut levels = [0; CATEGORIES.len()];
            for (slot, field) in levels.iter_mut().zip(LEVEL_FIELDS) {
                *slot = LEVELS
                    .iter()
                    .position(|level| Some(*level) == record[field].as_str())
                    .unwrap_or(0);
            }
            DebugLevelRecord { id: text(&record["Id"]), name: text(&record["DeveloperName"]), levels }
        })
        .collect()
}

pub fn parse_flags(result: &Value) -> Vec<TraceFlagRecord> {
    records(result)
        .iter()
        .map(|record| TraceFlagRecord {
            id: text(&record["Id"]),
            log_type: text(&record["LogType"]),
            entity_id: text(&record["TracedEntityId"]),
            entity_name: text(&record["TracedEntity"]["Name"]),
            created_by: text(&record["CreatedBy"]["Name"]),
            start: parse_time(&record["StartDate"]).or_else(|| parse_time(&record["CreatedDate"])),
            expiration: parse_time(&record["ExpirationDate"]),
            debug_level_id: text(&record["DebugLevelId"]),
        })
        .collect()
}

pub fn parse_users(result: &Value) -> Vec<UserRecord> {
    records(result)
        .iter()
        .map(|record| UserRecord {
            id: text(&record["Id"]),
            name: text(&record["Name"]),
            username: text(&record["Username"]),
        })
        .collect()
}

pub(crate) async fn query(soql: &str, tooling: bool, username: &str, cwd: &Path) -> Result<Value> {
    let mut args = vec!["data", "query", "--query", soql, "--target-org", username];
    if tooling {
        args.push("--use-tooling-api");
    }
    run_sf(&args, cwd).await
}

pub async fn load(username: &str, cwd: &Path) -> Result<LoggingData> {
    let levels = parse_levels(&query(LEVELS_QUERY, true, username, cwd).await?);
    let flags = parse_flags(&query(FLAGS_QUERY, true, username, cwd).await?);
    let users = parse_users(&query(USERS_QUERY, false, username, cwd).await?);
    Ok(LoggingData { levels, flags, users })
}

pub fn level_values(levels: &Levels) -> String {
    LEVEL_FIELDS
        .iter()
        .zip(levels)
        .map(|(field, level)| format!("{field}={}", LEVELS[*level]))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn level_record_values(name: &str, levels: &Levels) -> String {
    format!("DeveloperName={name} MasterLabel={name} {}", level_values(levels))
}

pub async fn create_record(sobject: &str, values: &str, username: &str, cwd: &Path) -> Result<String> {
    let result = run_sf(
        &[
            "data", "create", "record", "--use-tooling-api", "--sobject", sobject, "--values", values,
            "--target-org", username,
        ],
        cwd,
    )
    .await?;
    result["id"].as_str().map(str::to_string).ok_or_else(|| anyhow!("The org returned no record id"))
}

pub async fn update_record(sobject: &str, id: &str, values: &str, username: &str, cwd: &Path) -> Result<()> {
    run_sf(
        &[
            "data", "update", "record", "--use-tooling-api", "--sobject", sobject, "--record-id", id,
            "--values", values, "--target-org", username,
        ],
        cwd,
    )
    .await
    .map(drop)
}

pub async fn delete_record(sobject: &str, id: &str, username: &str, cwd: &Path) -> Result<()> {
    run_sf(
        &[
            "data", "delete", "record", "--use-tooling-api", "--sobject", sobject, "--record-id", id,
            "--target-org", username,
        ],
        cwd,
    )
    .await
    .map(drop)
}

pub fn trace_level_name(org: &str) -> String {
    let safe: String = org.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    format!("Zed_{safe}")
}

/// Makes sure `Zed_<org>` carries `levels` and that the user has a USER_DEBUG flag on it expiring in an hour.
pub async fn ensure_trace(
    username: &str,
    org: &str,
    levels: Levels,
    cwd: &Path,
) -> Result<DateTime<Utc>> {
    let name = trace_level_name(org);
    let existing = parse_levels(
        &query(&format!("SELECT Id, DeveloperName, {} FROM DebugLevel WHERE DeveloperName = '{name}'", LEVEL_FIELDS.join(", ")), true, username, cwd).await?,
    );
    let level_id = match existing.first() {
        Some(level) => {
            if level.levels != levels {
                update_record("DebugLevel", &level.id, &level_values(&levels), username, cwd).await?;
            }
            level.id.clone()
        }
        None => create_record("DebugLevel", &level_record_values(&name, &levels), username, cwd).await?,
    };
    let user = query(&format!("SELECT Id FROM User WHERE Username = '{username}'"), false, username, cwd).await?;
    let user_id = records(&user).first().map(|record| text(&record["Id"])).ok_or_else(|| anyhow!("Cannot find the user of {org}"))?;
    let expiration = Utc::now() + Duration::hours(1);
    let flags = parse_flags(
        &query(
            &format!("SELECT Id, LogType, TracedEntityId, StartDate, ExpirationDate, DebugLevelId FROM TraceFlag WHERE TracedEntityId = '{user_id}' AND LogType = 'USER_DEBUG'"),
            true,
            username,
            cwd,
        )
        .await?,
    );
    let values = format!("DebugLevelId={level_id} ExpirationDate={}", format_time(expiration));
    match flags.first() {
        Some(flag) => update_record("TraceFlag", &flag.id, &values, username, cwd).await?,
        None => {
            create_record("TraceFlag", &format!("TracedEntityId={user_id} LogType=USER_DEBUG {values}"), username, cwd)
                .await?;
        }
    }
    Ok(expiration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn levels_map_null_to_none_and_back() {
        let parsed = parse_levels(&json!({"records": [{
            "Id": "7dl1", "DeveloperName": "Dev", "ApexCode": "FINEST", "DataAccess": null, "System": "DEBUG"
        }]}));
        assert_eq!(parsed[0].name, "Dev");
        assert_eq!(parsed[0].levels[0], 7);
        assert_eq!(parsed[0].levels[3], 0);
        assert!(level_values(&parsed[0].levels).starts_with("ApexCode=FINEST ApexProfiling=NONE"));
        assert!(level_record_values("Dev", &parsed[0].levels).starts_with("DeveloperName=Dev MasterLabel=Dev "));
    }

    #[test]
    fn flags_and_times() {
        let parsed = parse_flags(&json!({"records": [{
            "Id": "7tf1", "LogType": "USER_DEBUG", "TracedEntityId": "005x",
            "TracedEntity": {"Name": "Ann"}, "CreatedBy": {"Name": "Bob"},
            "StartDate": null, "CreatedDate": "2026-11-03T16:47:39.000+0000", "ExpirationDate": "2026-11-03T17:47:39.000+0000", "DebugLevelId": "7dl1"
        }]}));
        assert_eq!(parsed[0].entity_name, "Ann");
        assert_eq!(parsed[0].created_by, "Bob");
        assert_eq!(format_time(parsed[0].start.unwrap()), "2026-11-03T16:47:39.000Z");
        assert_eq!(format_time(parsed[0].expiration.unwrap()), "2026-11-03T17:47:39.000Z");
        assert_eq!(log_type_label("DEVELOPER_LOG"), "Developer log");
    }

    #[test]
    fn trace_level_name_is_a_valid_developer_name() {
        assert_eq!(trace_level_name("FSL-Play.ground"), "Zed_FSL_Play_ground");
    }
}
