# Hermes in Rust — plan

Goal: your own Hermes. One Rust/egui codebase builds the desktop app and the phone app.
It talks to your Hermes gateway the same way the official apps do, and it ships with all your
plugins plus a strong default set of skills.

Status key: [x] done and verified · [~] started · [ ] not started

## 0. Gateway health (everything depends on this)
- [x] `runtime_draining`: the `eni` profile was deleted while the gateway was running (by `hermes-final.service`). Recreated it, restored its SOUL, restarted the gateway, disabled the timer.
- [x] Deployment session token for native clients: `~/.hermes/webapp/deployment-token` (0600) plus the systemd drop-in `session-token.conf`. The `/api/ws` login works (Rust probe connects).
- [ ] Chat is very slow or hangs. Thread dumps show turns stuck in `skill_utils.provably_same_skill` while the skill catalog is built (`~/.agents/skills` has 1878 `SKILL.md` files, across 18 profiles). Measure it, then fix: dedupe skills, or cache the catalog.
- [ ] 64 `stored identity mismatch` orphan sessions from the old `eni`. Archive them so recovery stops retrying.
- [ ] Paid fallback lane engaged (OpenRouter deepseek). Confirm the free providers work, or turn the paid fallback off.
- [ ] `eni` has no skills. Install a starter set into it.

## 1. Shared Rust core (`hermes-mobile` crate, will be renamed `hermes-rs`)
- [x] JSON-RPC over WebSocket client (`src/rpc.rs`): connect, call/response, events, server requests.
- [ ] Confirm `session.create` → `prompt.submit` → `message.delta`/`message.complete` end to end (blocked by 0).
- [ ] Session list, resume, rename, branch, interrupt, compress.
- [ ] Approval and clarify answers (`approval.respond`, `clarify.lock`).
- [ ] Profiles: list and switch; per-profile model picker.
- [ ] Image attach.

## 2. Phone app (Android, egui)
- [x] Builds as an APK (`cargo apk build --lib`; debug signed).
- [ ] Switch chat from the 8642 REST API to the `/api/ws` core.
- [ ] Pairing screen: paste a URL and token, or scan a QR code shown by the desktop app.
- [ ] Remote access via `tailscale serve --bg 9120` (never funnel).
- [ ] Screens that match the official app: chats, bot directory, chat, settings, share target.
- [ ] Notifications. The official push goes through Nous servers and can't be reused, so use a local poller or ntfy.
- [ ] Release signing keystore. Install with adb and test on R5CY425BGGX.

## 3. Desktop app (same crate, egui)
- [ ] Feature parity with the Electron desktop: chat, sessions, profiles, kanban, bots, radio, plugins, settings.
- [ ] File browser: your builds and projects, where they live on disk, open/reveal.
- [ ] Startup: tray, gateway status, restart button.
- Rewriting the Python gateway and agent in Rust is a separate, much larger project. Do it only after the clients ship.

## 4. Your own version: all plugins
Repos at github.com/hunterlaidlawwork. Only `free-council`, `lobby` and `powerkit` are installed now.
- [ ] Clone `hermes-stack` (the umbrella repo) and read `stack.json`.
- [ ] Install and verify each part: lobby-multiplayer(-rs), lobby-hub-rs, free-council-rs, hermes-powerkit, powerkit-android, audit-agent-rs, hermes-tui-rs, littlebit-hermes(-rs), bot-avatars-rs, researcher-loop-rs.
- [ ] Expose each plugin in the Rust desktop and phone apps.

## 5. Starter base for new users
- [ ] Read the Hermes plugin/skill market catalog (`plugins.catalog.lookup`, the hermes skills hub).
- [ ] Pick a starter pack: useful, safe, free. Write it as a manifest in the repo.
- [ ] First run installs the pack automatically, with progress shown and nothing personal shipped (public-safe rule).

## 6. SOUL rules
- [ ] Find the 71-rule SOUL prompt. Candidates: `hermes-rules` service output, `~/.hermes/SOUL.md` (98 lines).
- [ ] Make sure every profile inherits it (`hermes-rules` rebuild).

## 7. Test everything
- [ ] Gateway log scan after each change: zero ERROR.
- [ ] Desktop app: click through every panel and record what fails to load.
- [ ] Phone: install, pair over Tailscale, chat, approvals, file browser.
- [ ] Record each lesson learned in `~/.agents/skills/<name>/LESSONS.md`.

## Open questions for Hunter
- Where is the 71-rule SOUL file?
- Rename the crate to `hermes-rs` and give it its own GitHub repo under hunterlaidlawwork?

## Product definition (LO, 2026-12-18)

Original Hermes, rebuilt in Rust + egui for phone and desktop, with everything from
github.com/hunterlaidlawwork baked in. Ghidra is the tool for taking the official apps apart.

Official phone app (ai.nousresearch.hermes.mobile), measured from the installed APK in `re/official-apk/`:
native Kotlin/Compose; Lora serif UI font; screens: agents with nested sessions, chat, Kanban,
Plugins, Skills, Files (+PDF), Terminal, bot screen (noVNC), character avatars (catalog.json),
Notifications, Security, Look & Feel, Self-hosted instances; libs: WebRTC, pdfium, LaTeX (ratex), sentry.
Official desktop (Electron) sidebar: Chats, Agents, Connections, Hermes Market, Library, Routines, Inbox, Settings.

Bake-in map (public Rust repos on the account):
| Part | Repo | Where it lands in the app |
|---|---|---|
| Powerkit buttons (egui) | powerkit-android, hermes-powerkit | Plugins screen + one-tap actions |
| Group chat / multiplayer | lobby-hub-rs, lobby-multiplayer-rs | Lobby screen |
| Free model council | free-council-rs | Council screen |
| Research worker | researcher-loop-rs | Research screen |
| Local tiny models | littlebit-hermes-rs | Models screen |
| QA / audit agent | audit-agent-rs | Audit screen |
| Avatars | bot-avatars-rs | Agent avatars (replace initial circles) |
| Terminal UI | hermes-tui-rs | Terminal screen |
| Umbrella | hermes-stack | Version pins / installer |

Done so far: egui UI in the official look (black, Lora, round icon buttons, agent rows, bubbles,
pill composer), live over /api/ws; verified on desktop against the gateway, phone shows Settings.
Next: Skills, Plugins, Kanban, Files, Terminal screens; bake-in crates; pairing (no token paste); Ghidra pass on the official native libs.
