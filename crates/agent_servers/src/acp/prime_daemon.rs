//! Prime Agent's daemon socket. ACP cannot cut a session before a user message, the daemon can.
//! Protocol version 7 and the command names come from the Prime Agent binary and may change
//! between releases.

use acp_thread::ForkPoint;
use anyhow::{Context as _, Result, anyhow, bail};
use futures::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const PRIME_AGENT_NAME: &str = "prime-agent";

const PROTOCOL_NAME: &str = "prime-agent.daemon";
const PROTOCOL_VERSION: u32 = 7;
const MAX_SOCKET_PATH_BYTES: usize = 103;

pub fn socket_path(socket_override: Option<&str>, temp_dir: &Path, user_id: u32) -> PathBuf {
    if let Some(path) = socket_override {
        return PathBuf::from(path);
    }
    let relative = format!("prime-agent-rust-{user_id}/daemon.sock");
    let path = temp_dir.join(&relative);
    if path.as_os_str().len() > MAX_SOCKET_PATH_BYTES {
        return Path::new("/tmp").join(relative);
    }
    path
}

/// The daemon socket to reach when `agent_name` is Prime Agent and it offers ACP `session/fork`.
pub fn socket_for_agent(
    agent_name: Option<&str>,
    supports_session_fork: bool,
    socket_override: Option<&str>,
) -> Option<PathBuf> {
    if agent_name != Some(PRIME_AGENT_NAME) || !supports_session_fork || !cfg!(unix) {
        return None;
    }
    #[cfg(unix)]
    let user_id = unsafe { libc::getuid() };
    #[cfg(not(unix))]
    let user_id = 0;
    Some(socket_path(socket_override, &std::env::temp_dir(), user_id))
}

#[cfg(unix)]
pub async fn connect(socket_path: &Path) -> Result<Daemon<smol::net::unix::UnixStream>> {
    let stream = smol::net::unix::UnixStream::connect(socket_path)
        .await
        .with_context(|| format!("Failed to connect to the Prime daemon at {socket_path:?}"))?;
    Daemon::open(stream).await
}

#[cfg(not(unix))]
pub async fn connect(_socket_path: &Path) -> Result<Daemon<futures::io::Cursor<Vec<u8>>>> {
    bail!("The Prime daemon socket is only supported on Unix")
}

pub struct Daemon<Stream: AsyncRead + AsyncWrite + Unpin> {
    reader: BufReader<futures::io::ReadHalf<Stream>>,
    writer: futures::io::WriteHalf<Stream>,
    client_id: String,
    next_command_id: u64,
}

impl<Stream: AsyncRead + AsyncWrite + Unpin> Daemon<Stream> {
    pub async fn open(stream: Stream) -> Result<Self> {
        let (reader, writer) = futures::AsyncReadExt::split(stream);
        let mut daemon = Self {
            reader: BufReader::new(reader),
            writer,
            client_id: format!("daemon-client:{}", uuid::Uuid::new_v4()),
            next_command_id: 0,
        };
        daemon.read_line().await.context("Prime daemon hello")?;
        Ok(daemon)
    }

    async fn read_line(&mut self) -> Result<Value> {
        let mut line = String::new();
        if self.reader.read_line(&mut line).await? == 0 {
            bail!("The Prime daemon closed the connection");
        }
        Ok(serde_json::from_str(&line)?)
    }

    pub async fn command(&mut self, command: Value) -> Result<Value> {
        self.next_command_id += 1;
        let command_id = format!("zed_{}", self.next_command_id);
        let mut command = command;
        command["id"] = json!(command_id);
        let envelope = json!({
            "type": "command",
            "id": command_id,
            "protocol": {"name": PROTOCOL_NAME, "version": PROTOCOL_VERSION},
            "clientId": self.client_id,
            "command": command,
        });
        self.writer
            .write_all(format!("{envelope}\n").as_bytes())
            .await?;
        self.writer.flush().await?;

        loop {
            let response = self.read_line().await?;
            if response.get("id").and_then(Value::as_str) != Some(command_id.as_str()) {
                continue;
            }
            if response.get("success").and_then(Value::as_bool) != Some(true) {
                bail!("Prime daemon command failed: {response}");
            }
            return Ok(response.get("data").cloned().unwrap_or(Value::Null));
        }
    }
}

struct ForkableMessage {
    entry_id: String,
}

fn select_entry_id<'a>(messages: &'a [ForkableMessage], point: &ForkPoint) -> Result<&'a str> {
    if let Some(message_id) = &point.message_id
        && let Some(message) = messages
            .iter()
            .find(|message| &message.entry_id == message_id)
    {
        return Ok(&message.entry_id);
    }
    if messages.len() != point.user_message_count {
        bail!(
            "Zed shows {} user messages but Prime Agent has {}",
            point.user_message_count,
            messages.len()
        );
    }
    messages
        .get(point.user_message_index)
        .map(|message| message.entry_id.as_str())
        .ok_or_else(|| anyhow!("User message {} is out of range", point.user_message_index))
}

/// Cuts `session_id` just before the user message at `point` and returns the cut session's ID.
/// The daemon cuts in place, so `session_id` must be a copy, never a session the user has open.
pub async fn fork_before_message<Stream: AsyncRead + AsyncWrite + Unpin>(
    daemon: &mut Daemon<Stream>,
    session_id: &str,
    point: &ForkPoint,
) -> Result<String> {
    let sessions = daemon.command(json!({"type": "list", "all": true})).await?;
    let active_session_id = sessions["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|session| session["sessionId"].as_str() == Some(session_id))
        .and_then(|session| session["id"].as_str())
        .ok_or_else(|| anyhow!("The Prime daemon has no live session {session_id}"))?
        .to_string();

    let forkable = daemon
        .command(json!({
            "type": "get_user_messages_for_forking",
            "activeSessionId": active_session_id,
        }))
        .await?;
    let messages = forkable["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|message| {
            Some(ForkableMessage {
                entry_id: message["entryId"].as_str()?.to_string(),
            })
        })
        .collect::<Vec<_>>();
    let entry_id = select_entry_id(&messages, point)?.to_string();

    daemon
        .command(json!({
            "type": "fork",
            "activeSessionId": active_session_id,
            "entryId": entry_id,
        }))
        .await?;
    let state = daemon
        .command(json!({"type": "get_state", "activeSessionId": active_session_id}))
        .await?;
    state["sessionId"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("The Prime daemon did not report the forked session ID"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use futures::StreamExt as _;
    use smol::net::unix::UnixStream;

    fn point(message_id: Option<&str>, index: usize, count: usize) -> ForkPoint {
        ForkPoint {
            message_id: message_id.map(str::to_string),
            user_message_index: index,
            user_message_count: count,
        }
    }

    fn forkable(entry_ids: &[&str]) -> Vec<ForkableMessage> {
        entry_ids
            .iter()
            .map(|entry_id| ForkableMessage {
                entry_id: entry_id.to_string(),
            })
            .collect()
    }

    #[test]
    fn socket_path_prefers_the_override_then_the_temp_dir() {
        assert_eq!(
            socket_path(Some("/run/custom.sock"), Path::new("/var/tmp"), 501),
            PathBuf::from("/run/custom.sock")
        );
        assert_eq!(
            socket_path(None, Path::new("/var/tmp"), 501),
            PathBuf::from("/var/tmp/prime-agent-rust-501/daemon.sock")
        );
    }

    #[test]
    fn socket_path_falls_back_to_tmp_when_too_long_for_a_unix_socket() {
        let long_dir = format!("/var/folders/{}", "x".repeat(100));
        assert_eq!(
            socket_path(None, Path::new(&long_dir), 501),
            PathBuf::from("/tmp/prime-agent-rust-501/daemon.sock")
        );
    }

    #[test]
    fn only_prime_agent_with_session_fork_gets_a_daemon_socket() {
        let socket = Some("/run/prime.sock");
        assert_eq!(
            socket_for_agent(Some("prime-agent"), true, socket),
            Some(PathBuf::from("/run/prime.sock"))
        );
        assert_eq!(socket_for_agent(Some("prime-agent"), false, socket), None);
        assert_eq!(socket_for_agent(Some("claude-code"), true, socket), None);
        assert_eq!(socket_for_agent(None, true, socket), None);
    }

    #[test]
    fn entry_is_chosen_by_message_id_before_position() {
        let messages = forkable(&["e1", "e2", "e3"]);
        assert_eq!(
            select_entry_id(&messages, &point(Some("e2"), 0, 3)).unwrap(),
            "e2"
        );
    }

    #[test]
    fn entry_falls_back_to_position_when_counts_agree() {
        let messages = forkable(&["e1", "e2", "e3"]);
        assert_eq!(
            select_entry_id(&messages, &point(None, 2, 3)).unwrap(),
            "e3"
        );
        assert_eq!(
            select_entry_id(&messages, &point(Some("unknown"), 1, 3)).unwrap(),
            "e2"
        );
    }

    #[test]
    fn entry_is_refused_when_position_cannot_be_trusted() {
        let messages = forkable(&["e1", "e2"]);
        assert!(select_entry_id(&messages, &point(None, 1, 3)).is_err());
    }

    async fn fake_daemon(stream: UnixStream, received: &mut Vec<Value>) {
        let (reader, mut writer) = futures::AsyncReadExt::split(stream);
        writer
            .write_all(b"{\"type\":\"daemon_hello\"}\n")
            .await
            .unwrap();
        let mut lines = BufReader::new(reader).lines();
        while let Some(line) = lines.next().await {
            let envelope: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let command = envelope["command"].clone();
            let data = match command["type"].as_str().unwrap() {
                "list" => json!({"sessions": [
                    {"id": "active-other", "sessionId": "other"},
                    {"id": "active-copy", "sessionId": "copy"},
                ]}),
                "get_user_messages_for_forking" => json!({"messages": [
                    {"entryId": "e1", "text": "one"},
                    {"entryId": "e2", "text": "two"},
                ]}),
                "fork" => json!({"cancelled": false, "selectedText": "two"}),
                "get_state" => json!({"sessionId": "forked"}),
                other => panic!("unexpected command {other}"),
            };
            received.push(envelope.clone());
            let response = json!({
                "id": envelope["id"],
                "type": "response",
                "command": command["type"],
                "success": true,
                "data": data,
            });
            writer
                .write_all(format!("{response}\n").as_bytes())
                .await
                .unwrap();
        }
    }

    #[test]
    fn fork_cuts_the_copy_before_the_chosen_message_and_returns_the_new_session() {
        smol::block_on(async {
            let (client, server) = UnixStream::pair().unwrap();
            let mut received = Vec::new();
            let client_side = async {
                let mut daemon = Daemon::open(client).await.unwrap();
                let forked = fork_before_message(&mut daemon, "copy", &point(Some("e2"), 1, 2))
                    .await
                    .unwrap();
                drop(daemon);
                forked
            };
            let (forked, ()) = futures::join!(client_side, fake_daemon(server, &mut received));

            assert_eq!(forked, "forked");
            let types = received
                .iter()
                .map(|envelope| envelope["command"]["type"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                types,
                ["list", "get_user_messages_for_forking", "fork", "get_state"]
            );
            let fork = &received[2];
            assert_eq!(
                fork["protocol"],
                json!({"name": "prime-agent.daemon", "version": 7})
            );
            assert_eq!(fork["command"]["activeSessionId"], "active-copy");
            assert_eq!(fork["command"]["entryId"], "e2");
            assert!(
                fork["clientId"]
                    .as_str()
                    .unwrap()
                    .starts_with("daemon-client:")
            );
        });
    }

    #[test]
    fn fork_fails_when_the_daemon_has_no_such_live_session() {
        smol::block_on(async {
            let (client, server) = UnixStream::pair().unwrap();
            let mut received = Vec::new();
            let client_side = async {
                let mut daemon = Daemon::open(client).await.unwrap();
                let result = fork_before_message(&mut daemon, "missing", &point(None, 0, 2)).await;
                drop(daemon);
                result
            };
            let (result, ()) = futures::join!(client_side, fake_daemon(server, &mut received));

            assert!(result.is_err());
            assert_eq!(received.len(), 1);
        });
    }
}
