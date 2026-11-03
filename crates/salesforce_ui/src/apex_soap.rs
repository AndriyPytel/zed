use crate::sf::{run_sf, sf_path};
use anyhow::{Result, anyhow};
use std::path::{Path, PathBuf};
use util::command::{Stdio, new_command};

pub const LEVELS: [&str; 8] = [
    "NONE", "ERROR", "WARN", "INFO", "DEBUG", "FINE", "FINER", "FINEST",
];

/// UI label and SOAP `LogCategory` name. The Apex WSDL has no Data Access category, so the
/// panel does not offer one.
pub const CATEGORIES: [(&str, &str); 10] = [
    ("Apex Code", "Apex_code"),
    ("Apex Profiling", "Apex_profiling"),
    ("Callout", "Callout"),
    ("Database", "Db"),
    ("NBA", "Nba"),
    ("System", "System"),
    ("Validation", "Validation"),
    ("Visualforce", "Visualforce"),
    ("Wave", "Wave"),
    ("Workflow", "Workflow"),
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExecuteResult {
    pub compiled: bool,
    pub success: bool,
    pub compile_problem: Option<String>,
    pub exception_message: Option<String>,
    pub exception_stack_trace: Option<String>,
    pub line: i64,
    pub column: i64,
    pub debug_log: String,
}

impl ExecuteResult {
    pub fn headline(&self) -> String {
        if !self.compiled {
            return format!(
                "Compile error: {} (line {}, column {})",
                self.compile_problem.as_deref().unwrap_or("unknown"),
                self.line,
                self.column
            );
        }
        if !self.success {
            let mut text = format!(
                "Exception: {}",
                self.exception_message.as_deref().unwrap_or("unknown")
            );
            if let Some(stack) = &self.exception_stack_trace {
                text.push('\n');
                text.push_str(stack);
            }
            return text;
        }
        "Success.".to_string()
    }

    pub fn output(&self) -> String {
        format!("{}\n{}", self.headline(), self.debug_log)
    }
}

pub fn level_name(level: usize) -> &'static str {
    match level {
        0 => "None",
        1 => "Error",
        2 => "Warn",
        3 => "Info",
        4 => "Debug",
        5 => "Fine",
        6 => "Finer",
        _ => "Finest",
    }
}

pub fn build_request(session_id: &str, code: &str, levels: &[usize]) -> String {
    let mut categories = String::new();
    for ((_, category), level) in CATEGORIES.iter().zip(levels) {
        categories.push_str(&format!(
            "<apex:categories><apex:category>{category}</apex:category><apex:categoryLevel>{}</apex:categoryLevel></apex:categories>",
            level_name(*level)
        ));
    }
    format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<soapenv:Envelope xmlns:soapenv="http://schemas.xmlsoap.org/soap/envelope/" xmlns:apex="http://soap.sforce.com/2006/08/apex">"#,
            "<soapenv:Header><apex:DebuggingHeader>{categories}</apex:DebuggingHeader>",
            "<apex:SessionHeader><apex:sessionId>{session}</apex:sessionId></apex:SessionHeader></soapenv:Header>",
            "<soapenv:Body><apex:executeAnonymous><apex:String>{code}</apex:String></apex:executeAnonymous></soapenv:Body>",
            "</soapenv:Envelope>"
        ),
        categories = categories,
        session = xml_escape(session_id),
        code = xml_escape(code),
    )
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn xml_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find(';') else { break };
        let entity = &rest[1..end];
        let decoded = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(character) => out.push(character),
            None => out.push_str(&rest[..=end]),
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn tag_text(xml: &str, name: &str) -> Option<String> {
    let mut search = 0;
    while let Some(found) = xml[search..].find(name) {
        let at = search + found;
        search = at + name.len();
        let before = xml[..at].chars().next_back();
        if !matches!(before, Some('<') | Some(':')) {
            continue;
        }
        let tail = &xml[search..];
        if let Some(body) = tail.strip_prefix('>') {
            let end = body.find("</")?;
            return Some(xml_unescape(&body[..end]));
        }
        return None;
    }
    None
}

pub fn parse_response(xml: &str) -> Result<ExecuteResult> {
    if let Some(fault) = tag_text(xml, "faultstring") {
        return Err(anyhow!("{fault}"));
    }
    let flag = |name| tag_text(xml, name).as_deref() == Some("true");
    let number = |name| tag_text(xml, name).and_then(|n| n.parse().ok()).unwrap_or(-1);
    if tag_text(xml, "success").is_none() {
        return Err(anyhow!("unexpected response from the Apex API"));
    }
    Ok(ExecuteResult {
        compiled: flag("compiled"),
        success: flag("success"),
        compile_problem: tag_text(xml, "compileProblem"),
        exception_message: tag_text(xml, "exceptionMessage"),
        exception_stack_trace: tag_text(xml, "exceptionStackTrace"),
        line: number("line"),
        column: number("column"),
        debug_log: tag_text(xml, "debugLog").unwrap_or_default(),
    })
}

/// Executes anonymous Apex through the SOAP API because `sf apex run` cannot set per-category
/// log levels. Credentials come from `sf org display`; the token only ever lives in a
/// 0600 temp file passed to curl, never in argv.
pub async fn execute_anonymous(
    username: &str,
    code: &str,
    levels: &[usize],
    cwd: &Path,
) -> Result<ExecuteResult> {
    let display = run_sf(&["org", "display", "--target-org", username], cwd).await?;
    let token = display["accessToken"]
        .as_str()
        .ok_or_else(|| anyhow!("no access token for {username}"))?;
    let instance = display["instanceUrl"]
        .as_str()
        .ok_or_else(|| anyhow!("no instance URL for {username}"))?;
    let api_version = display["apiVersion"].as_str().unwrap_or("64.0");
    let url = format!("{instance}/services/Soap/s/{api_version}");

    let request = build_request(token, code, levels);
    let file = write_private_temp(&request)?;
    let output = new_command("curl")
        .args(["-sS", "--max-time", "300", "-X", "POST"])
        .args(["-H", "Content-Type: text/xml; charset=UTF-8"])
        .args(["-H", "SOAPAction: \"\""])
        .arg("--data-binary")
        .arg(format!("@{}", file.display()))
        .arg(&url)
        .env("PATH", sf_path())
        .stdin(Stdio::null())
        .output()
        .await;
    std::fs::remove_file(&file).ok();
    let output = output.map_err(|error| anyhow!("failed to start curl: {error}"))?;
    if !output.status.success() {
        return Err(anyhow!(
            "{}",
            String::from_utf8_lossy(&output.stderr).trim().to_string()
        ));
    }
    parse_response(&String::from_utf8_lossy(&output.stdout))
}

fn write_private_temp(contents: &str) -> Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = std::env::temp_dir().join(format!(
        "zed-anon-apex-{}-{}.xml",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(contents.as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_carries_levels_and_escapes_code() {
        let levels = vec![4; CATEGORIES.len()];
        let xml = build_request("tok", "if (a < b && c) {}", &levels);
        assert!(xml.contains("<apex:category>Db</apex:category><apex:categoryLevel>Debug</apex:categoryLevel>"));
        assert!(xml.contains("if (a &lt; b &amp;&amp; c) {}"));
    }

    #[test]
    fn parses_success_and_log() {
        let xml = r#"<soapenv:Envelope><soapenv:Header><DebuggingInfo><debugLog>12:00:00.0 (1)|USER_DEBUG|[1]|DEBUG|a &lt; b</debugLog></DebuggingInfo></soapenv:Header><soapenv:Body><executeAnonymousResponse><result><column>-1</column><compileProblem xsi:nil="true"/><compiled>true</compiled><exceptionMessage xsi:nil="true"/><line>-1</line><success>true</success></result></executeAnonymousResponse></soapenv:Body></soapenv:Envelope>"#;
        let result = parse_response(xml).unwrap();
        assert!(result.compiled && result.success);
        assert_eq!(result.compile_problem, None);
        assert!(result.debug_log.ends_with("a < b"));
        assert!(result.output().starts_with("Success.\n"));
    }

    #[test]
    fn parses_compile_error_and_fault() {
        let xml = "<result><column>5</column><compileProblem>Unexpected token</compileProblem><compiled>false</compiled><line>2</line><success>false</success></result>";
        let result = parse_response(xml).unwrap();
        assert_eq!(result.headline(), "Compile error: Unexpected token (line 2, column 5)");
        let fault = "<soapenv:Fault><faultstring>INVALID_SESSION_ID</faultstring></soapenv:Fault>";
        assert_eq!(parse_response(fault).unwrap_err().to_string(), "INVALID_SESSION_ID");
    }
}
