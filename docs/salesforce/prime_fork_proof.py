"""ZED-9 proof: fork a Prime session from a chosen user message through the daemon.

Needs a running Prime daemon (any `prime-agent --mode acp` starts one). Uses a throwaway
session dir, so the real session store is untouched. No model call is made.
Usage: python3 prime_fork_proof.py [N]   (N = 1-based user message to fork from, default 2)
"""
import asyncio
import json
import os
import subprocess
import sys
import tempfile
import uuid

PRIME = os.path.expanduser("~/.local/bin/prime-agent")
PROTOCOL = {"name": "prime-agent.daemon", "version": 7}
CLIENT_ID = "daemon-client:" + str(uuid.uuid4())


def write_session(session_dir, session_id, cwd, turns=3):
    entries = [{"type": "session", "version": 3, "id": session_id, "timestamp": "2026-11-13T00:00:00.000Z", "cwd": cwd, "rlmDepth": 0}]
    parent = None
    for n in range(1, turns + 1):
        for role, text in (("user", f"question {n}"), ("assistant", f"answer {n}")):
            entry_id = f"e{len(entries):07x}"
            message = {"role": role, "content": [{"type": "text", "text": text}], "timestamp": 1792145047584 + len(entries) * 1000}
            if role == "assistant":
                cost = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}
                message.update({"api": "faux", "provider": "faux", "model": "faux-1", "diagnostics": [], "stopReason": "stop",
                                "usage": {"input": 1, "output": 1, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 2, "cost": cost}})
            entries.append({"type": "message", "id": entry_id, "parentId": parent, "timestamp": "2026-11-13T00:00:00.000Z", "message": message})
            parent = entry_id
    with open(os.path.join(session_dir, f"{session_id}.jsonl"), "w") as file:
        file.write("".join(json.dumps(entry) + "\n" for entry in entries))


class Acp:
    async def start(self, cwd, session_dir):
        self.process = await asyncio.create_subprocess_exec(
            PRIME, "--mode", "acp", "--session-dir", session_dir, cwd=cwd, limit=1 << 26,
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
        self.next_id = 0

    async def request(self, method, params):
        self.next_id += 1
        line = json.dumps({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}) + "\n"
        self.process.stdin.write(line.encode())
        await self.process.stdin.drain()
        updates = []
        while True:
            message = json.loads(await asyncio.wait_for(self.process.stdout.readline(), 30))
            if message.get("id") == self.next_id and "method" not in message:
                return message["result"], updates
            updates.append(message)


class Daemon:
    async def open(self, socket_path):
        self.reader, self.writer = await asyncio.open_unix_connection(socket_path, limit=1 << 26)
        await self.reader.readline()
        self.next_id = 0

    async def command(self, command):
        self.next_id += 1
        command_id = f"proof_{self.next_id}"
        envelope = {"type": "command", "id": command_id, "protocol": PROTOCOL, "clientId": CLIENT_ID, "command": {**command, "id": command_id}}
        self.writer.write((json.dumps(envelope) + "\n").encode())
        await self.writer.drain()
        while True:
            response = json.loads(await asyncio.wait_for(self.reader.readline(), 30))
            if response.get("id") == command_id:
                assert response["success"], response
                return response["data"]


def replayed_texts(updates):
    return [u["params"]["update"]["content"]["text"] for u in updates if u.get("params", {}).get("update", {}).get("sessionUpdate", "").endswith("message_chunk")]


async def main(fork_from):
    work = tempfile.mkdtemp(prefix="zed9-proof-")
    session_dir = os.path.join(work, "sessions")
    os.makedirs(session_dir)
    source_id = str(uuid.uuid4())
    write_session(session_dir, source_id, work)

    acp = Acp()
    await acp.start(work, session_dir)
    capabilities, _ = await acp.request("initialize", {"protocolVersion": 1, "clientCapabilities": {}, "clientInfo": {"name": "zed9-proof", "version": "0"}})
    print("sessionCapabilities:", capabilities["agentCapabilities"]["sessionCapabilities"])
    _, replay = await acp.request("session/load", {"sessionId": source_id, "cwd": work, "mcpServers": []})
    print("source replay:", replayed_texts(replay))

    # 1. ACP session/fork copies the whole session into a new live session.
    copy, _ = await acp.request("session/fork", {"sessionId": source_id, "cwd": work, "mcpServers": []})
    copy_id = copy["sessionId"]

    # 2. The daemon command `fork` cuts the copy just before the chosen user message, in place.
    socket_path = os.environ.get("PRIME_AGENT_DAEMON_SOCKET") or os.path.join(os.environ.get("TMPDIR", "/tmp"), f"prime-agent-rust-{os.getuid()}", "daemon.sock")
    daemon = Daemon()
    await daemon.open(socket_path)
    sessions = (await daemon.command({"type": "list", "all": True}))["sessions"]
    active_id = next(s["id"] for s in sessions if s.get("sessionId") == copy_id)
    user_messages = (await daemon.command({"type": "get_user_messages_for_forking", "activeSessionId": active_id}))["messages"]
    print("user messages:", user_messages)
    target = user_messages[fork_from - 1]
    forked = await daemon.command({"type": "fork", "activeSessionId": active_id, "entryId": target["entryId"]})
    print("fork result:", forked)
    state = await daemon.command({"type": "get_state", "activeSessionId": active_id})
    forked_id = state["sessionId"]
    print("forked session id:", forked_id, "(copy id was", copy_id + ")")

    # 3. ACP session/load of the new id shows the truncated transcript.
    _, replay = await acp.request("session/load", {"sessionId": forked_id, "cwd": work, "mcpServers": []})
    print("forked replay:", replayed_texts(replay))
    with open(os.path.join(session_dir, f"{forked_id}.jsonl")) as session_file:
        header = json.loads(session_file.readline())
    print("parentSession:", header.get("parentSession"))

    acp.process.kill()
    subprocess.run([PRIME, "stop", active_id], check=False, capture_output=True)
    live = [s["id"] for s in (await daemon.command({"type": "list", "all": True}))["sessions"] if work in (s.get("sessionFile") or "")]
    for session_id in live:
        subprocess.run([PRIME, "stop", session_id], check=False, capture_output=True)


asyncio.run(main(int(sys.argv[1]) if len(sys.argv) > 1 else 2))
