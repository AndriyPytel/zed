use std::path::{Path, PathBuf};

use gpui::{App, Entity};
use project::Project;
use util::command::{Stdio, new_command};

pub(crate) const SCHEME: &str = "sfid:";

fn target_org(root: &Path) -> Option<String> {
    let config = std::fs::read_to_string(root.join(".sf/config.json")).ok()?;
    let config: serde_json::Value = serde_json::from_str(&config).ok()?;
    config.get("target-org")?.as_str().map(str::to_string)
}

fn parse_open_url(stdout: &[u8]) -> Option<String> {
    let envelope: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    envelope
        .pointer("/result/url")?
        .as_str()
        .map(str::to_string)
}

/// Opens the record in the browser through `sf org open --url-only`. The URL carries a session
/// token, so it is handed to the browser and never shown or logged.
pub(crate) fn open_record(id: &str, project: &Entity<Project>, cx: &mut App) {
    let root: Option<PathBuf> = project
        .read(cx)
        .visible_worktrees(cx)
        .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
        .find(|root| root.join("sfdx-project.json").exists());
    let Some((root, org)) = root.and_then(|root| target_org(&root).map(|org| (root, org))) else {
        return;
    };
    let id = id.to_string();
    cx.spawn(async move |cx| {
        let home = std::env::var("HOME").unwrap_or_default();
        let path = std::env::var("PATH").unwrap_or_default();
        let output = new_command("sf")
            .args([
                "org",
                "open",
                "--target-org",
                &org,
                "--path",
                &format!("/{id}"),
            ])
            .args(["--url-only", "--json"])
            .env(
                "PATH",
                format!("{home}/.local/bin:/opt/homebrew/bin:{path}"),
            )
            .current_dir(&root)
            .stdin(Stdio::null())
            .output()
            .await
            .ok()?;
        let url = parse_open_url(&output.stdout)?;
        cx.update(|cx| cx.open_url(&url));
        Some(())
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_is_read_from_the_cli_envelope() {
        let envelope = br#"{"status":0,"result":{"url":"https://x.my.salesforce.com/secur/frontdoor.jsp?sid=1"}}"#;
        assert_eq!(
            parse_open_url(envelope).as_deref(),
            Some("https://x.my.salesforce.com/secur/frontdoor.jsp?sid=1")
        );
        assert_eq!(parse_open_url(b"{\"status\":1}"), None);
    }
}
