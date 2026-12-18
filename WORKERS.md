# WORKERS.md — contract for parallel workers

Goal: the whole official Hermes phone + desktop app in Rust (egui/eframe), same code on both, plus Hunter's Rust stack built in.
Read first: `OFFICIAL.md` (what the official app is), `AUDIT.md` (gap list), `PLAN.md`. Then do ONLY your task below.

## 0. Hard rules (violating any of these fails your task)
- **Rust only.** No Python/Node/shell for app logic. (Shell is fine for running cargo.)
- **Work in a private copy, never in `~/projects/hermes-mobile/src`.**
  ```bash
  W=/tmp/claude-1000/s/826311574419/scratchpad/work-<yourname>
  mkdir -p "$W" && rsync -a --exclude target --exclude target-workers --exclude re --exclude incoming ~/projects/hermes-mobile/ "$W/"
  cd "$W"
  CARGO_TARGET_DIR=$HOME/projects/hermes-mobile/target-workers cargo check --lib      # shared build cache; may print "Blocking waiting for file lock": wait, do NOT kill anything
  ```
  Use `cargo check`/`cargo test --lib` only. **Never run the GUI, `cargo run`, `cargo apk`, adb, xdotool, or take screenshots** (parallel GUI runs steal each other's focus; the integrator verifies visually).
- **Only edit the files you own** (your task names them). You may create new files only if your task allows it. Never edit another worker's file, `Cargo.toml`, or anything in `~/projects/hermes-mobile/src`.
- **Deliver** by copying every file you created/changed (same relative path) into `~/projects/hermes-mobile/incoming/<yourname>/` plus:
  - `NOTES.md`: what works, which gateway methods you used (with the exact params), what is NOT done and why.
  - `deps.toml` (only if you need crates): the lines to add under `[dependencies]` (and `[target.'cfg(target_os = "android")'.dependencies]` if Android-only). Prefer crates already in `Cargo.toml` (egui, serde_json, ureq, tungstenite). Any new crate must compile for `--target aarch64-linux-android` (`cargo check --lib --target aarch64-linux-android` works without the NDK).
- **Never delete** anything. **Never publish/push/commit/create repos.** Never touch `~/.hermes` config, other projects, or the source repos under `~/Projects/*` (read-only for you).
- **Gateway = read-only for you.** You may call the live gateway ONLY for read-only methods (list/get/describe/catalog/status/options style) to learn real response shapes, using the local tool: `~/projects/hermes-mobile/target/debug/call http://127.0.0.1:9120 "$(cat ~/.hermes/webapp/deployment-token)" <method> '<json>'` (append `CALL_SESSION=1` env to inject a session id for session methods). Do NOT call anything that creates, deletes, installs, toggles, configures, runs jobs, sends messages or submits prompts (costs money / changes the user's real agent). Implement mutations from the gateway source and the official desktop source, and cover them with unit tests on sample JSON instead.
- **Real data only.** No invented lists, fake counts, placeholder "demo" content or fabricated results. Empty and error states must say what is true ("No routines yet", "Failed: <real error>").
- **Measure, then claim.** Your final report quotes real command output (`cargo check` tail, test results). If something does not compile or you could not verify it, say so plainly.
- Plain, short, blunt comments explaining WHY. Smallest code that does the job. Keep `cargo check --lib` warning-free for your own file.
- Must work on **phone (narrow, touch, Lora serif look) and desktop (`self.wide`, official violet look)**. Touch targets >= 44px on phone.

## 1. Where to look (read-only references)
- Gateway source (Python): `~/.hermes/hermes-agent/tui_gateway/` — methods in `methods_*.py` (`@method("x.y")`), REST plugins in `~/.hermes/hermes-agent/plugins/*/dashboard/plugin_api.py`, CLI in `~/.hermes/hermes-agent/hermes_cli/`.
- Official desktop UI source (TypeScript, the spec for layout/behaviour): `~/projects/hermes-mobile/re/nous-src/hermes-agent/apps/desktop/src/app/<area>/` and `.../src/components/`, design rules `apps/desktop/DESIGN.md`, strings in `src/i18n` or `src/locales`.
- Official phone APK (reverse-engineered, no source exists): `~/projects/hermes-mobile/re/official-apk/`.
- Live official desktop app is running on this machine (do not interact with it).
- Hunter's stack repos: `~/Projects/<repo>` (read-only).

## 2. App cheat-sheet (all in `src/lib.rs`, reachable in your file via `use super::*;`)
- `pub struct HermesApp` — private fields are accessible from child modules. Useful: `client: Option<Client>`, `conn: Conn` (`Off|Connecting|On`), `status: String` (shown by `self.status_line(ui)`; prefix "Failed" shows red), `wide: bool`, `screen: Screen`, `profiles: Vec<ProfileRow>`, `sessions: Vec<SessionRow>`, `sid: Option<String>` (open chat), `util_sid: Option<String>` (a utility session for session-bound methods), `settings.base_url/token`, `ctx: egui::Context`.
- Calls: `c.call("method", json!({..})) -> Answer` where `type Answer = Receiver<Result<Value, String>>`; poll with `rx.try_recv()` each frame. REST: `self.rest("GET", "/api/...".into(), None) -> Answer` (adds the auth header; use for `/api/...` paths such as Kanban `/api/plugins/kanban/...`).
- Pattern (store `Option<Answer>` in your `State`): `if let Some(rx) = &self.<you>.rx { if let Ok(r) = rx.try_recv() { self.<you>.rx = None; match r { Ok(v) => ..., Err(e) => self.status = format!("Failed: {e}") } } }` at the top of `<you>_ui`. The socket and `rest` already request a repaint when an answer lands.
- Navigation: `self.header(ui, "Title") -> bool` draws title + Back (phone) and returns true if Back was pressed (then `return`). `self.open_screen(Screen::X)` switches screens and calls your `<mod>_open()`.
- Look: constants `CARD, BUBBLE, MUTED, ACCENT` (phone) and `D_BG, D_RAIL, D_PANEL, D_CARD, D_ACTIVE, D_COMPOSER, D_BORDER, D_PRIMARY, D_BADGE, D_FG, D_HEAD, D_SUB` (desktop, sampled from the official app). Fonts: `bold()` family for headings (Oswald on desktop, Lora Bold on phone). Widgets: `list_row`, `nav_row`, `cmd_row`, `round_btn(ui, Icon::..)`, `paint_avatar`. Branch on `self.wide` for the two looks.
- Existing screens you can call/borrow from: `skills_ui`, `plugins_ui`, `connections_ui`, `kanban_ui`, `files_ui`, `commands_ui`, and loaders `load_skills`, `load_plugins`, `load_connections`.
- Known live facts: `commands.catalog` (sessionless) returns 108 slash commands / 1863 skills; `cli.exec {argv}` runs `hermes <argv>` (blocklist enforced); `profiles.list/create/describe/configure/set_asset/get_asset` exist as RPC, profile rename/delete are REST `PATCH|DELETE /api/profiles/<name>` (see `apps/desktop/src/api/profiles.ts`); connectors RPCs: `connectors.list|catalog|accounts|connect|tools|policy.get|policy.set|accounts.rename|accounts.remove`; plugins via `plugins.manage {action:list|toggle}`; skills via `skills.manage {action:list|browse|install}`; `shell.exec` needs a session id; session-less methods reject an injected `session_id`.

## 3. Tasks (one per worker; your name is the heading)

### shell — owner of `src/lib.rs` (and new files `src/shell.rs`, `src/chatlist.rs` if you want)
You are the only worker allowed to edit `lib.rs`. Make the app shell match the official app and make phone = same app collapsed:
- Desktop: nav rail (logo + search icon, vector nav icons, grouped sections, Notifications + Settings pinned at the bottom), Chats panel with bordered agent cards (avatar via `avatars::texture` falling back to the letter circle, name, one-line description, "No chats yet"/"N chats", selected agent expands to its chats with relative times), top tab strip of open chats with "+" and close, bottom status bar (Home | Off | version; real values only), Ctrl+N / Ctrl+K / Ctrl+W shortcuts.
- Phone: replace the chip grid with a bottom navigation bar (Chats, Agents, Market, Library, More) and a "More" sheet listing every screen; keep Back working everywhere; never trap the user on Settings when offline.
- Session management in the Chats list: rename, delete (confirm), search (find the real RPC names in `tui_gateway`: session.rename/delete/search...).
- Keep every existing behaviour working (connect, chat, approvals, skills, kanban, files, commands). Do not edit other workers' files; if a stub signature in another module is inadequate, adapt your call site.
- Deliver the full `src/lib.rs` + any new files you created.

### composer — owner of `src/composer.rs`
Make the chat composer match the official one: multiline input (Enter sends on desktop, Shift+Enter newline, phone Enter = newline + send button), "+" attach menu (file via `android::pick_file()` on phone; on desktop use the `rfd` crate if it compiles, else a path field) with attachment chips and upload through the real gateway method (find it: image/file attach in `tui_gateway`, e.g. `image.attach`/`input.detect_drop`), model chip that opens a model picker (`model.options` + the real set method) , reasoning-level chip (Low/Med/High etc. — find the real method/slash), mic button calling `self.voice_toggle()`, slash-command autocomplete popup (`complete.slash` RPC and/or `self.cmds`) when input starts with `/`, queue/steer/stop while busy (`prompt.interrupt`, `/queue`, `/steer` — verify names in source), approval card styling, clarify requests (`clarify.respond`). Use `self.input`, `self.send()`, `self.busy`, `self.approval`. Keep `composer_ui(&mut self, ui)` as the entry point.

### transcript — owner of `src/transcript.rs`
Match the official transcript: user bubble (violet-tinted `#07162c` on desktop), assistant text via `markdown::render`, tool-call cards via `toolcards::render_tool`, reasoning blocks via `toolcards::render_reasoning`, streaming indicator, per-message actions (copy, retry, branch, edit/rewind: find the real methods), usage/cost footer if the gateway sends it, scroll-to-bottom button, error/fallback notices (e.g. "Model fallback: … key limit exceeded" must render as a notice card). Record tool/reasoning/usage events in your `State` from `transcript_event(kind, payload)` (look at `tui_gateway` event names: `tool.start`, `tool.complete`, `reasoning.delta`, `message.complete`, ...). Load history on resume if the gateway returns it (`session.resume` payload / `session.history`). Interleave by turn order.

### render — owner of `src/markdown.rs` and `src/toolcards.rs`
Pure rendering functions (signatures are fixed by the stubs; keep them). `markdown::render`: headings, paragraphs, bold/italic/strike, inline code, fenced code blocks (monospace, copy button, language tag), lists (nested), blockquotes, links (click opens via `android::open_url` or egui hyperlink), tables, horizontal rules, task lists, simple LaTeX shown as monospace. Hand-write a small CommonMark-subset parser (or use `pulldown-cmark` if it compiles for android). Unit-test the parser. `toolcards`: collapsible card per tool call (icon by tool name, args summary, status spinner/ok/fail, truncated result with expand), diff rendering for edit tools, terminal-output styling for shell tools; reasoning block collapsed by default. Look at the official `components/assistant-ui` and `components/chat` sources.

### agents — owners of `src/agents.rs` and `src/avatars.rs`
Official Agents page (`app/agents`, `app/profiles`): list of agents (profiles) with avatar/description/model/chat counts, detail editor (`profiles.describe` + `profiles.configure`: soul, description, model/provider, skills on/off, toolsets, MCP servers), create dialog (`profiles.create` with name, description, clone_from, soul, model), rename (REST PATCH), delete (REST DELETE, with confirm + typed name), export/import if present (`apps/desktop/src/api/profiles.ts`), set avatar (`profiles.set_asset`/`get_asset`). `avatars::texture` must produce the ink-style avatars using Hunter's `bot-avatars-rs` (`~/Projects/bot-avatars-rs`: procedural Rust PNG generator — depend on it or port the generator; seed = agent name; cache textures).

### market — owner of `src/market.rs`
Hermes Market (`app/capabilities`, 19k lines of official UI; port the essentials): tab bar Skills | Plugins | Connectors | Messaging | Toolsets. Skills: installed list + hub browse/search/install + enable/disable per profile (`skills.manage`, official `skills-tab.tsx`, `catalog/skill-catalog.tsx`), Plugins (`plugins.manage` list/toggle, `plugins-tab.tsx`), Connectors (all `connectors.*` RPCs: catalog, connect flow with `operation.status/wake`, accounts rename/remove, tools + policy get/set), Toolsets (find the RPC: `tools.list`/`toolsets`), Messaging (platform setup status; official `app/messaging`). You may reuse `skills_ui/plugins_ui/connections_ui` internally or reimplement in your file. Note `skills.manage search` is broken upstream: use browse + local filter.

### routines — owner of `src/routines.rs`
Routines = cron (`app/cron`): list jobs with schedule/next run/last status, create (prompt, schedule text, profile, delivery), edit, pause/resume, run now, delete, run history/output. Find the gateway interface (`cron.*` RPCs or REST under `/api/cron`, CLI `hermes cron`); read-only probing only. Also show the emergency pause state (`hermes pause`/`resume` via `cli.exec`).

### inbox — owner of `src/inbox.rs`
Inbox + Notifications (`app/inbox`): the list of items needing attention (approvals, finished background work, errors), mark read/dismiss, open the related chat. Also provide `pub(crate) fn unread_count(&self) -> usize` on `HermesApp` for the shell's badge, and call `android::notify` for new items when the app is backgrounded. Find the real source of inbox items in `tui_gateway` / plugins / official `app/inbox`.

### prefs — owner of `src/prefs.rs`
Full Settings (`app/settings`): Connection (address + token form copied from the existing `settings_ui`, including Paste token on Android, QR scan via `android::scan_qr`, connect/disconnect, test), Model & provider (`model.options`, set default), Appearance (theme preset list from `apps/shared/src/theme-presets.ts`: nous, github, catppuccin, noir, ...; light/dark; accent; font size; layout density — persist in `self.settings`-style storage via eframe persistence/serde and apply through egui visuals), Gateway (status, machines `machines.*`, version), Voice, Notifications, Advanced (config get/set via `config.get`/`config.set`), About (what `load_about` shows today). Real values only.

### library — owner of `src/library.rs`
Library = artifacts (`app/artifacts`): list/preview/open/save/delete generated outputs (find REST/RPC: `artifacts.*`, `/api/artifacts`), grouped by chat/agent, image/text/html preview, share (`android::open_url`/share), search. Also merge the existing Files browser entry (`files_ui`) as a second tab "Files" so Library covers both.

### messaging — owner of `src/messaging.rs`
Two sub-tabs: Messaging (platform connections: Telegram/Discord/Slack/Signal/WhatsApp… status, pairing codes via `hermes pairing` over `cli.exec`, channel allowlists; official `app/messaging`) and Webhooks (`app/webhooks`: dynamic subscriptions list/create/delete/test via `hermes webhook` or REST). Read-only probing only; implement mutations from source.

### center — owner of `src/center.rs`
Three official pages as tabs: Command center (`app/command-center`: live overview of agents, running sessions, usage/cost, health, pause/resume), Starmap (`app/starmap`: relationship/graph view of agents, skills, memory — draw with egui painter, force-directed or radial), Session import (`app/session-import`: import chats from other agents, `hermes migrate`/import RPCs). Use real data from `session.list`, `profiles.list`, `insights`/`usage` CLI via `cli.exec`.

### platform — owner of `src/android.rs` and `src/voice.rs`
Implement the Android JNI helpers (all must be harmless no-ops on desktop, `#[cfg(target_os = "android")]` for the JNI parts): `notify` (NotificationChannel + notification, runtime POST_NOTIFICATIONS permission), `pick_file` (ACTION_OPEN_DOCUMENT via activity result — needs a way to receive activity results with android-activity; design it and document), `open_url` (ACTION_VIEW), `scan_qr` (camera + decode; pure-Rust QR decode crate if it compiles for android such as `rqrr`; camera frame access via JNI/ndk camera2 — if not feasible in this architecture, implement a "paste from clipboard" fallback and say so). Move the existing `android_clipboard` helper's JNI approach into here (re-export is fine; do not edit lib.rs: add `pub(crate) fn clipboard() -> Option<String>`). `voice.rs`: dictation via the best feasible route (Android `SpeechRecognizer` through JNI, or recording PCM with `AudioRecord` and sending it to the gateway's transcription method if one exists — find `voice.*`/`stt` in `tui_gateway`), plus TTS via Android `TextToSpeech`. Document the permissions needed for `Cargo.toml` `[[package.metadata.android.uses_permission]]` in NOTES.md.

### ghidra — deliverable is a report only: `incoming/ghidra/GHIDRA.md`
Use Ghidra (`analyzeHeadless` + scripts) and/or the `rea` MCP tools on the official phone APK in `re/official-apk/` (native libs under `lib/arm64-v8a`, dex, assets, resources, manifest). Produce a measured inventory: every screen/activity, permissions, native libs and what each does (WebRTC, pdfium, LaTeX, noVNC bot screen, characters catalog, push), network endpoints and RPC method names found in strings/dex, fonts/colors/dimens from resources, navigation graph, and a prioritized list of features the Rust app still lacks. Quote evidence (file path + string/offset). No Rust files.

### council — owner of `src/council.rs`
Built-in free-council: integrate Hunter's `~/Projects/free-council-rs` (track free LLM models, paste keys on the phone, run councils across free models). Screen with: model/key list (keys stored securely on device, never logged), run a council question, show each model's answer + a synthesis, honest labelling of which models actually answered. See "Stack integration" below.

### research — owner of `src/research.rs`
Integrate `~/Projects/researcher-loop-rs` (free research worker: BluePages free skills + open science APIs): a Research screen to start a research loop on a topic, show progress, sources and the resulting notes; save results to the Library path it uses.

### audit — owner of `src/audit.rs`
Integrate `~/Projects/audit-agent-rs` (Rust QA/bug/audit agent: build gates, secrets, license, git/CI hygiene): an Audit screen that runs its checks on a chosen project folder (desktop) or against the PC via `cli.exec`/shell (phone), shows findings by severity with file:line, and can send a finding to a chat.

### littlebit — owner of `src/littlebit.rs`
Integrate `~/Projects/littlebit-hermes-rs` (tiny local models made from your own skills: packs, distillation, serving): LittleBit screen listing packs/models, status of serving, start/stop and distill actions as the crate exposes them, honest progress and errors.

### lobby — owner of `src/lobby.rs`
Integrate `~/Projects/lobby-hub-rs` (mobile-first group chat hub + plugins) and `~/Projects/lobby-multiplayer-rs` (multi-agent board + group router): Lobby screen with rooms/groups, messages from agents/profiles, claims/participants as the crates define.

### powerkit — owner of `src/powerkit.rs`
Integrate `~/.config/hermes-powerkit` (hermes-powerkit: profiles, skills, local models, knowledge…) and `~/Projects/powerkit-android` (one-click Powerkit buttons: std-only HTTP hub + native egui app): Powerkit screen exposing its one-click actions (install/update/sync/consolidate/doctor etc.) as buttons with live output, confirm steps for anything that changes the machine.

### terminal — owners of `src/terminal.rs` and `src/stackhub.rs`
`terminal.rs`: an in-app terminal screen built from Hunter's `~/Projects/hermes-tui-rs` (Ratatui front-end: streaming chat, markdown…) — on desktop a real PTY terminal emulator widget in egui running `hermes`/shell (use `portable-pty` + a small VT parser such as `vte` if they compile), on phone a remote terminal through the gateway (`shell.exec` / `terminal.*` methods; find them). `stackhub.rs`: "Stack" page for `~/Projects/hermes-stack` (one clone, every part): list every stack repo with local path, git branch/dirty state/last commit (read via `std::process::Command git` on desktop; on phone via `cli.exec`/`shell.exec`), versions, and links to open each repo's screen in the app.

## 4. Stack integration rules (council, research, audit, littlebit, lobby, powerkit, terminal, avatars)
1. Read the repo's README and `Cargo.toml`. 2. If it is a `lib` crate that passes `cargo check --lib --target aarch64-linux-android` in your copy with a `path = "/home/hunter/Projects/<repo>"` dependency, use it (put the dependency line in `deps.toml`). 3. Otherwise port the needed logic into your module file, function by function, keeping behaviour identical (comment where each piece came from) — do not copy secrets, keys or personal data. 4. On phone, anything that needs a desktop-only capability (spawning processes, local files outside the app) must go through the gateway (`cli.exec`/`shell.exec`) and say so in the UI. 5. Never modify the source repo.

## 5. Final report (your last message to the integrator, <= 15 lines)
Files delivered (paths), last `cargo check --lib` tail, tests run + result, gateway methods used, what is not done. No prose padding.
