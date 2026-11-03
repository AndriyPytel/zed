# Agents UX report

## Plan
1. agent_ui: `AgentPanel::open_new_thread_with_agent` (selects + persists agent, opens new tab) and `new_session_agent_menu` (Zed Agent + `agent_server_store.external_agents()` + registry names/icons, same data as the panel toolbar menu).
2. sidebar: "New Session" split button: main = `create_new_entry` (panel's selected agent = last used); chevron = PopoverMenu with the agent menu.
3. Sidebar rows already show the agent icon (`resolve_agent_icon`); name not added.
4. markdown/agent_ui: local images (abs path, file://, relative to worktree root, `<img>`), png/jpg/gif/webp/svg, max width = message width.

## Checklist
- [ ] 1 menu fn in agent_ui
- [ ] 2 split button
- [ ] 3 local images
- [ ] full build, commit

## Added tasks
- [ ] 3 rows: right cost + relative time, muted; spinner when running
- [ ] 4 chat: context usage used/size near model selector
- [ ] 5 sidebar footer: Settings + AI Usage ring (find source or document gap)
- [ ] 6 dropdown like Air: icons, check on default, Manage Agents..., main "New Session"

## Findings
- Context usage already rendered in the chat (CircularProgress ring + tooltip, thread_view `render_token_usage`); added a visible "used / max" label.
- Plan-limit usage: no source. `strings` on prime-agent finds only error categories (quota_exceeded, rate_limited), `isQuotaParked`; no limits/usage ACP method or `_meta`. Footer = Settings only; AI Usage ring not built.
- Local images: agent_ui `resolve_agent_image` handled abs/relative/https and markdown handles `<img>`; added `file://` (percent-decoded).

## Done
- Split button (≡ New Session + chevron); menu: Zed Agent + agent_server_store agents with icons, ✓ on panel's selected agent (persisted as last-used), "Manage Agents…" -> agent settings.
- Rows: cost ("$x.xx", live threads only; not persisted) + time in the right-hand timestamp; running spinner already existed in ThreadItem. Agent icon already shown per row; name not added.
- Footer: Settings button (agent settings). AI Usage ring: not built (no source).
- Context usage label "used / max" in chat.

## Follow-up A/B
- A: cost per session = sum of `message.usage.cost.total` over `~/.prime/agent/sessions/<session_id>.jsonl` (`type:"message"` lines; filename = ACP session id). Scanned in a background task, cached by mtime+size (`sidebar/src/session_usage.rs`); file cost wins over live ACP cost. Currency assumed USD. Child (subagent) session costs not included.
- B: setting key `agent.ai_usage.command` is read straight from ~/.config/zed/settings.json (not in the settings schema: settings_content is outside the allowed crates, so the editor may warn about an unknown key). Command prints `{"limits":[{"name","used_percent","resets_at"}]}`; footer ring = max used_percent; popover = bars + reset; refresh every 5 min and on popover open.
- ~/.local/bin/claude-usage: keychain "Claude Code-credentials" -> GET api.anthropic.com/api/oauth/usage (anthropic-beta oauth-2025-04-20, needs a User-Agent). Real call OK: returned `7d` 25%; null windows (five_hour) omitted. Endpoint rate-limits (a rapid second call failed); on failure the sidebar keeps the last value. ~/.config/zed/settings.json: only `agent.ai_usage.command` added.
