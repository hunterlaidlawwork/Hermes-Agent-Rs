# Agent modes — Chat / Plan / Build

Every Hermes surface carries the same three modes. In this Rust client (desktop + Android) the chat
composer shows a **Mode** dropdown (Chat / Plan / Build) in the composer control row, next to the
Style, Model and Reasoning controls.

| Mode | What the agent may do |
|------|------------------------|
| `chat` | Pure conversation. No tools run at all; every tool call is refused by the gateway with a CHAT-mode note. |
| `plan` | Read-only research and planning (`read_file`, `search_files`, `web_search`, `web_extract`, `session_search`, skills, vision). No terminal, edits, builds or commits. |
| `build` | Full agent (default, backwards compatible): tools, terminal, edits, builds. |

## Switching

- **Phone / desktop (this app):** open the **Mode** dropdown above the message input and pick
  **Chat**, **Plan** or **Build**.
  The choice is kept per session in the app and sent as the `mode` field on every
  `prompt.submit`; the gateway also stores it and echoes it back in `session.info.agent_mode` on
  resume, so reopening the chat restores the mode.
- **Official desktop:** segmented picker in the chat composer (per-chat, persisted; bot chats
  default to Chat).
- **CLI / TUI / messaging:** `/mode [chat|plan|build]` for the current chat; `hermes mode
  [chat|plan|build]` for the profile default (`agent.mode`, default `build`).
- **Gateway API:** RPC `session.mode` (`{session_id, mode?}` — omit `mode` to read),
  `prompt.submit {..., mode}`, and REST `PATCH /api/sessions/{id} {"mode": "..."}` /
  `GET /api/sessions/{id}` (`agent_mode`).

## Enforcement lives in the gateway

- Prompt directive: injected through the API-time ephemeral system prompt (`agent/agent_modes.py`)
  so the cached system prompt stays byte-stable when the mode changes.
- Tool dispatcher: `agent/tool_executor.py::_dispatch_authorized_once` hard-blocks every call the
  mode forbids before plugin hooks, guardrails or executors run. Unknown tools default-deny in
  chat/plan.

## Files in this repo

- `src/composer.rs` — Mode dropdown (Chat/Plan/Build), per-session mode state, mode RPC on pick,
  `mode` field on queued `prompt.submit`.
- `src/lib.rs` — `mode` on `prompt.submit`, sync from `session.resume` / `session.info`.
- `src/composer.rs` tests — `agent_mode_state_and_wire` (normalization, labels, wire JSON).
