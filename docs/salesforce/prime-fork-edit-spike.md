# ZED-9: fork and edit Prime threads through the Prime daemon

Spike finding. The ZED-3 epic implemented it: the daemon client is `crates/agent_servers/src/acp/prime_daemon.rs` and the fork is `PrimeSessionFork` in `crates/agent_servers/src/acp/v1.rs`. Proof script: `docs/salesforce/prime_fork_proof.py`.
Probed against `prime-agent 0.10.2-apytel.2` on a throwaway session dir; no model call was made.

## Short answer

Fork-from-message works today with two calls on top of what ACP already gives Zed:

1. ACP `session/fork` copies the whole session into a new live session.
2. The daemon command `fork {activeSessionId, entryId}` cuts that copy just before the chosen user message and returns the message text.

Then ACP `session/load` of the new session id replays the shortened transcript.
Edit = the same, then send the (edited) returned text as the next prompt.

## Prime calls

| Need | Call | Surface |
| --- | --- | --- |
| Fork the whole session (clone at the end) | `session/fork {sessionId, cwd, mcpServers}` -> new `sessionId` | ACP. Advertised as `agentCapabilities.sessionCapabilities.fork`. Zed's v1 client never calls it |
| List forkable user messages | `get_user_messages_for_forking {activeSessionId}` -> `[{entryId, text}]` | daemon socket |
| Fork before message N | `fork {activeSessionId, entryId}` -> `{cancelled, selectedText}` | daemon socket |
| Find `activeSessionId` | `list {all:true}`, pick the row whose `sessionId` equals the ACP session id | daemon socket |
| Read the new id | `get_state {activeSessionId}` -> `sessionId`, `sessionFile` | daemon socket |
| Open the result | `session/load {sessionId}` | ACP |

- `entryId` equals the `messageId` on ACP `user_message_chunk` updates during `session/load` replay (agent chunks too). Zed already receives it.
- The `fork` command keeps the history before the chosen user message and drops it and everything after. `selectedText` is that message's text, for the edit box.
- "Fork keeping message N and its answer": fork at the next user message's `entryId`. For the last message use ACP `session/fork` alone.
- The new session header carries `parentSession` = the source file path.
- `session/list` is implemented in this build (older notes say it is not).
- `new_session {parentSession}`, `navigate_tree {targetId}` and `switch_session {entryId, position}` also exist as daemon commands. Not needed; not probed.

## Trap: `fork` replaces the live session in place

The daemon `fork` swaps the session behind the same `activeSessionId`. The old session id stops replaying (`session/load` of it returns no messages). So never run it on the user's open thread:
- Fork: run it on the copy from `session/fork`. The original stays untouched. (This is the proof.)
- Edit: same flow, then Zed must move the thread to the new session id.

A separate `prime-agent --mode rpc` process also has `get_fork_messages` and `fork`, but it cannot open a session that the daemon holds: `Error: Session is already active in <id>`. It only works for closed sessions. Not a usable path for live threads.

## How Zed reaches the daemon next to ACP

- Same socket the ACP agent uses: `$PRIME_AGENT_DAEMON_SOCKET`, else `${TMPDIR}/prime-agent-rust-$(id -u)/daemon.sock` (`/tmp/...` when that path is over 103 bytes). Zed starts `prime-agent --mode acp`, which starts the daemon if needed.
- Newline-delimited JSON over a unix socket. The daemon sends `{"type":"daemon_hello", protocol:{name:"prime-agent.daemon",version:7}, ...}` first.
- Each command is wrapped: `{"type":"command","id":ID,"protocol":{"name":"prime-agent.daemon","version":7},"clientId":"daemon-client:<uuid>","command":{"type":"...","id":ID,...}}`. Without the `protocol` object the daemon answers `Daemon commands require protocol 7 or newer`.
- Reply: `{"id":ID,"type":"response","command":"...","success":true,"data":{...}}`.
- No auth step was needed for the same user. The wire format was captured by proxying `prime-agent --daemon-socket <proxy> list`.
- Protocol version 7 and the command names come from the binary, not from documentation. Expect them to change between Prime releases.

## What Zed needed

This is the list the spike produced. The epic implemented it with `prime_daemon.rs` and `PrimeSessionFork` instead of `AgentSessionTruncate`: edit forks the session before the message and opens the fork as a new thread.

Fork (new thread from message N):
- A "Fork from here" action on user messages. It needs `AcpThread` to expose the Prime `entryId`.
- A Prime daemon client in `agent_servers` (socket path, envelope, `list` / `fork` / `get_state`).
- Flow: `session/fork` -> daemon `fork` -> `session/load` new id -> open as a new thread. Needs the `unstable` ACP `fork` method in the v1 client (`agent-client-protocol = 5.0.0` with `unstable` is already on).

Edit (replace message N):
- `AgentConnection::truncate` returns `None` for ACP v1 (`crates/agent_servers/src/acp/v1.rs:2080`), so `can_rewind_to` is false and the button is hidden. Prime needs an `AgentSessionTruncate` implementation.
- `can_rewind_to` also requires `client_id.is_some()`. User messages replayed from the agent get `client_id: None` (`push_user_content_block_from_agent`); only their protocol id (`MessageIdentity::Legacy`) is set. The truncate path must resolve the Prime `entryId` from the protocol id.
- `AcpThread::rewind` truncates entries in place and keeps the session id. Prime truncate yields a new session id, so the thread must be re-pointed or re-opened on the new id. This is a design change in `acp_thread`, not a drop-in.

## Open

- Live prompts: does a prompt sent by Zed come back with a `messageId` equal to the Prime `entryId`? Needs a real model call; not tested.
- `_meta.jetbrains.air.fork` appears as a string in the binary (and a function `air_fork_leafs`). I tried about 50 shapes in `session/fork` `_meta` and the capability handshake; none cut the copy. The meaning is unknown. Not needed: the daemon `fork` command does the cut.
- Whether the daemon `fork` command is stable across Prime releases. No Prime source available.
