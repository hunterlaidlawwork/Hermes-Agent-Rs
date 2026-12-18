# Credits

Hermes-Agent-Rs stands on the work of the repos and crates below. Thank you to every creator and
maintainer — none of this would exist without you.

## Repositories

| Repo | What we use from it | Thanks |
|---|---|---|
| [NousResearch/hermes-agent](https://github.com/NousResearch/hermes-agent) | The Hermes gateway, its JSON-RPC/REST protocol, and the official desktop/phone apps used as the parity reference | Thank you to Nous Research and every Hermes contributor |
| [hunterlaidlawwork/hermes-stack](https://github.com/hunterlaidlawwork/hermes-stack) | The umbrella manifest, install order and stack contract | Thank you to the maintainer |
| [hunterlaidlawwork/hermes-powerkit](https://github.com/hunterlaidlawwork/hermes-powerkit) | Powerkit actions, the compressed knowledge base, rules and SOUL tooling | Thank you to the maintainer |
| [hunterlaidlawwork/free-council-rs](https://github.com/hunterlaidlawwork/free-council-rs) | Free-model council: model list, keys, answers and synthesis | Thank you to the maintainer |
| [hunterlaidlawwork/lobby-hub-rs](https://github.com/hunterlaidlawwork/lobby-hub-rs) | Group-question HTTP hub (`:8790`) | Thank you to the maintainer |
| [hunterlaidlawwork/lobby-multiplayer-rs](https://github.com/hunterlaidlawwork/lobby-multiplayer-rs) | Multi-agent board, claims and group router | Thank you to the maintainer |
| [hunterlaidlawwork/researcher-loop-rs](https://github.com/hunterlaidlawwork/researcher-loop-rs) | `research-worker` crate: research loops, sources, notes, datasets | Thank you to the maintainer |
| [hunterlaidlawwork/audit-agent-rs](https://github.com/hunterlaidlawwork/audit-agent-rs) | Repo and stack audit CLI and findings format | Thank you to the maintainer |
| [hunterlaidlawwork/littlebit-hermes-rs](https://github.com/hunterlaidlawwork/littlebit-hermes-rs) | Local skill runtime and tiny-model packs | Thank you to the maintainer |
| [hunterlaidlawwork/bot-avatars-rs](https://github.com/hunterlaidlawwork/bot-avatars-rs) | Procedural ink avatar generator | Thank you to the maintainer |
| [hunterlaidlawwork/hermes-tui-rs](https://github.com/hunterlaidlawwork/hermes-tui-rs) | Terminal front-end and streaming chat model | Thank you to the maintainer |
| [hunterlaidlawwork/powerkit-android](https://github.com/hunterlaidlawwork/powerkit-android) | One-click Powerkit hub (`:8788`) and Android app | Thank you to the maintainer |
| [hunterlaidlawwork/host-exec-rs](https://github.com/hunterlaidlawwork/host-exec-rs) | Host Exec screen: token-gated loopback host-command bridge (`host-exec status|policy|receipts|call`) | Thank you to the maintainer |
| [hunterlaidlawwork/config-ref-rs](https://github.com/hunterlaidlawwork/config-ref-rs) | Claude Ref screen: clean-room Claude Code config inspector and importer/exporter | Thank you to the maintainer |
| [hunterlaidlawwork/platform-dev-rs](https://github.com/hunterlaidlawwork/platform-dev-rs) | Platform Dev screen: multi-platform dev and emulation CLI | Thank you to the maintainer |
| [rtk-ai/rtk](https://github.com/rtk-ai/rtk) | Command-output proxy (`rtk`, Apache-2.0, pinned release v0.49.0) that compresses terminal output before it reaches the model | Thank you to the RTK project and contributors |
| [kerrz2020/hermes-rtk-rewrite](https://github.com/kerrz2020/hermes-rtk-rewrite) | Community Hermes plugin (Apache-2.0) whose fail-open `pre_tool_call` hook rewrites terminal commands through `rtk rewrite`; mirrors RTK's own `hooks/hermes/rtk-rewrite`; not affiliated with rtk-ai | Thank you to kerrz2020 and contributors |

## Crates

| Crate | Version | What we use it for | Thanks |
|---|---|---|---|
| [egui](https://github.com/emilk/egui) | 0.38 | Immediate-mode GUI | Thank you to Emil Ernerfeldt and the egui contributors |
| [eframe](https://github.com/emilk/egui/tree/main/crates/eframe) | 0.38 | Desktop and Android app shell for egui | Thank you to Emil Ernerfeldt and the eframe contributors |
| [winit](https://github.com/rust-windowing/winit) | 0.30 | Windowing / Android native activity | Thank you to the winit contributors |
| [serde](https://github.com/serde-rs/serde) / [serde_json](https://github.com/serde-rs/json) | 1.x | JSON serialization | Thank you to Erick Tryzelaar, David Tolnay and contributors |
| [ureq](https://github.com/algesten/ureq) | 3.x | Blocking HTTP client for REST calls | Thank you to Martin Algesten and contributors |
| [tungstenite](https://github.com/snapview/tungstenite-rs) | 0.28 | WebSocket client for gateway JSON-RPC | Thank you to the tungstenite contributors |
| [rfd](https://github.com/PolyMeilex/rfd) | 0.15 | Native file dialogs (desktop) | Thank you to PolyMeilex and contributors |
| [log](https://github.com/rust-lang/log) | 0.4 | Logging facade | Thank you to the Rust log contributors |
| [jni](https://github.com/jni-rs/jni-rs) | 0.21 | Android JNI bridge | Thank you to the jni-rs contributors |
| [ndk-context](https://github.com/rust-mobile/ndk) | 0.1 | Android NDK context | Thank you to the rust-mobile contributors |
| [android_logger](https://github.com/nercury/android_logger-rs) | 0.15 | Android logcat output | Thank you to the android_logger contributors |
| [image](https://github.com/image-rs/image) | 0.25 | PNG/JPEG decode for Library previews | Thank you to the image-rs contributors |
| [base64](https://github.com/marshallpierce/rust-base64) | 0.23 | Base64 for attachments | Thank you to Marshall Pierce and contributors |
| [rqrr](https://github.com/WanzenBug/rqrr) | 0.10 | QR decoding for the phone pairing scanner | Thank you to the rqrr contributors |
| [portable-pty](https://github.com/wez/wezterm/tree/main/pty) | 0.9 | PTY backend for the in-app terminal | Thank you to Wez Furlong and the wezterm contributors |
| [vte](https://github.com/alacritty/vte) | 0.15 | VT escape-sequence parser for the in-app terminal | Thank you to the Alacritty/vte contributors |
| [keyring](https://github.com/hwchen/keyring-rs) | 3 | OS keychain storage for the gateway token and provider keys | Thank you to the keyring-rs contributors |

## AI assistance

**AI-assisted:** Anthropic Claude via the Claude Code CLI (`claude -p`), OpenAI Codex CLI (`codex exec`), and
DeepSeek (`deepseek/deepseek-v4.1-flash-1214` via OpenRouter) for delegated parts — run with Hermes Powerkit
tooling. Thank you to Anthropic, OpenAI, DeepSeek and Nous Research.

People and roles: [CONTRIBUTORS.md](CONTRIBUTORS.md).

If something here is missing or mis-credited, open an issue and it gets fixed.

## Licence

Original code in this repository is dual-licensed under MIT OR Apache-2.0, at your option — see
[LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE). The repositories and crates listed
above keep their own licences.
