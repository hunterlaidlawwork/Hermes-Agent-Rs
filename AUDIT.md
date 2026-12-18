# Audit — Hermes Rust app vs official Hermes + Hunter's Rust stack (2026-12-18)

Measured, not estimated. Sources: official desktop v1.0.7 screenshot, `re/nous-src/hermes-agent` @ ce0338f, `PARITY.md`, `Cargo.toml`.

## 1. Official app surface vs this app
| Official (route / piece)            | Here today                                  | Status   |
|-------------------------------------|---------------------------------------------|----------|
| Chats: new chat, stream, approvals  | Chat works over WS, approvals, resume       | PARTIAL  |
| Chats panel: agent cards, "This device Connected", per-agent chats, relative times | flat list, no grouping | MISSING |
| Tab strip (multi-chat tabs, "+")    | none                                        | MISSING  |
| Welcome-back stage + centered composer | none (phone home list only)             | MISSING  |
| Composer: attach "+", model chip, reasoning "Med", mic, send | text + send only          | MISSING  |
| Agents / profiles page (/profiles, /agents) | list + start chat                    | PARTIAL  |
| Connections (/connections)          | read-only catalog/accounts                  | PARTIAL  |
| Hermes Market (/capabilities)       | skills browse/install, plugins toggle       | PARTIAL  |
| Library (/artifacts)                | file browser (different feature)            | MISSING  |
| Routines (/cron)                    | none                                        | MISSING  |
| Inbox (/inbox)                      | none                                        | MISSING  |
| Messaging, Webhooks                 | none                                        | MISSING  |
| Command center, Starmap, session import | none                                    | MISSING  |
| Notifications, search, command palette (Ctrl+K), Ctrl+N | none                     | MISSING  |
| Settings (themes, model, gateway, layout) | read-only About                       | MISSING  |
| Status bar (Home / Off / version)   | none                                        | MISSING  |
| Theme: violet near-black, Oswald + Mona Sans | black + Lora (phone), blue guess (desktop) | WRONG |
| Gateway RPC methods                 | 14 of 160 used                              | 8.8%     |
| Voice, image attach, clarify, push  | none                                        | MISSING  |
Extra (ours, not official): Kanban, Plugins screen, Files browser.

## 2. Hunter's Rust stack (all pushed 2026-12-18, all cloned in ~/Projects)
Baked into this app today: **0 of 11**.
powerkit-android, hermes-powerkit, lobby-hub-rs, lobby-multiplayer-rs, free-council-rs, researcher-loop-rs,
littlebit-hermes-rs, audit-agent-rs, bot-avatars-rs, hermes-tui-rs, hermes-stack.

## 3. Order of work (decided)
1. Three-column desktop shell + official theme/fonts (this change).
2. Phone = same shell collapsed (bottom nav replaces rail; chats panel becomes the Home screen).
3. Composer parity: model chip, reasoning, attach, mic.
4. Routines, Inbox, Library, Messaging, Webhooks, Settings screens (REST/RPC confirmed from gateway source first).
5. Bake stack crates as path deps, one per PR-sized step: bot-avatars-rs (avatars) -> free-council-rs -> researcher-loop-rs
   -> audit-agent-rs -> littlebit-hermes-rs -> lobby-hub-rs/multiplayer -> powerkit.
6. Ghidra pass on official phone native libs for anything the desktop source does not explain.

## Progress log
- 2026-12-18: three-column desktop shell (rail 200px / chats panel 340px / stage), measured violet palette, Oswald + Mona Sans — DONE, verified on desktop.
- 2026-12-18: Commands screen — 2071 entries (110 slash, 1863 skills, 74 `hermes` CLI, 24 noname), live from `commands.catalog`,
  run via slash.exec / command.dispatch / cli.exec, confirm step for risky ones, Ctrl+K — DONE, `hermes status` verified end to end.
- 2026-12-18: phone APK rebuilt with the same code (installed 10:21:06). NOT verified on device: phone sat on the PIN screen.
- Next (decided order): composer parity (model/reasoning/attach/mic), tab strip, status bar, Agents page (create/rename/delete profile),
  Hermes Market tabs (Skills, Plugins, Connectors, Messaging, Toolsets), Routines, Inbox, Settings. Stack crates after that.
