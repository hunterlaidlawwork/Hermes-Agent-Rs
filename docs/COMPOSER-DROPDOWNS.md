# Composer dropdowns — Mode, Style, Model, Reasoning

The Rust client (`src/composer.rs`, desktop + Android, same control row) has four dropdowns above
the message pill. The row is `horizontal_wrapped`, so it wraps on phone portrait and stays on one
line on landscape/desktop.

## Mode dropdown

- Control: **Build ▾** / **Plan ▾** / **Chat ▾** chip. Opens a list with one row per mode and a
  one-line hint; the active mode is ticked.
- Modes: `chat` (no tools run), `plan` (read-only research), `build` (full agent). Unknown values
  normalize to `build`.
- Wire: picking calls gateway RPC `session.mode {session_id, mode}`; every `prompt.submit`
  (including queued sends) carries `mode`. Syncs from `session.resume` / `session.info`
  (`info.agent_mode` or top-level `agent_mode`). See `docs/AGENT-MODES.md`.

## Style dropdown

- Control: **Balanced ▾** etc. chip. Opens a chip list of every style:
  `concise`, `balanced`, `creative`, `formal`, `technical`, `academic`, `playful`, `persuasive`,
  `custom`.
- **Custom**: tapping Custom reveals a free-text field (`custom_style`) and a **Use** button.
  Selecting it sends `style: "custom"` plus `custom_style: "<text>"`.
- Per-session state: `style` + `style_custom` are kept per session id in composer state and stored
  server-side through gateway RPC `session.style`:

  | Direction | Params | Reply |
  |-----------|--------|-------|
  | GET | `{session_id}` | `{session_id, style, custom_style?}` |
  | SET | `{session_id, style}` (+ `custom_style` for `custom`) | same as GET |

  Known style names: `concise`, `balanced`, `creative`, `formal`, `technical`, `academic`,
  `playful`, `persuasive`, `custom`. Unknown values normalize to `balanced`.
- `prompt.submit` always carries `style` (normalized); for Custom it also carries
  `custom_style` when non-empty.
- Sync: when a session is opened the client sends `session.style {session_id}` once and applies the
  reply; `session.resume` and `session.info` payloads (`style` / `custom_style`, top-level or under
  `info`) also update the picker.
- **Older gateway / missing RPC**: a `method not found` / `-32601` / `not implemented` error keeps
  the local choice and sets status "Style saved locally (gateway has no session.style yet)." A GET
  error is ignored silently. No dead end when the server half is absent.

## Model dropdown with capability filter

- Reads gateway `model.options` (`providers[].models` / `providers[].capabilities`).
- Above the model list a filter chip row appears: **All** plus only the capabilities that at least
  one model in the catalog actually has, in this order: **Chat, Vision, Image, Video, Audio,
  Embeddings, Code**.
- Capability flags come from `capabilities[model]` when the gateway sends them:
  - boolean aliases: `chat`/`text`, `vision`/`supports_vision`/`image_input`/`attachment`,
    `image`/`image_generation`/`image_output`, `video`/`video_generation`/`video_output`,
    `audio`/`audio_generation`/`tts`/`transcription`/`speech`, `embeddings`/`embedding`,
    `code`/`coding`;
  - modality arrays: `modalities`, `input_modalities`, `output_modalities` (`image`, `video`,
    `audio`, `text`, `embedding`, …);
  - explicit `false` wins over the name heuristic.
- When the gateway catalog has no flags yet, the client infers families from model ids:
  `gemini*`, `claude-3/4*`, `gpt-4o/4.1/5*`, `*vision*`, `*vl` → Vision;
  `imagen*`, `dall-e*`, `gpt-image*`, `*image*`, `flux*`, `seedream*` → Image;
  `veo*`, `sora*`, `kling*`, `runway*`, `hailuo*` → Video;
  `*tts*`, `whisper*`, `parakeet*`, `*audio*`, `voxtral*`, `speech*`, `*transcrib*` → Audio;
  `*embed*` → Embeddings (and not Chat); `codex*`, `codestral*`, `*coder*`, `devstral*`,
  `starcoder*` → Code. Pure media / embedding families are hidden from the Chat filter.
- Model rows stay selectable per session through `config.set {key: "model", session_id,
  value: "<model> --provider <slug>"}` exactly as before (including the expensive-model confirm
  flow). Search text and the capability filter combine.
- Reasoning chip visibility still follows the selected model's `capabilities[model].reasoning` /
  `can_disable_reasoning`.

## Spelling fix and Next suggestions

- **Fix spelling** chip in the composer control row: local pure-Rust dictionary + heuristic pass
  (`src/composer_assist.rs::spell_fix`). Fixes common typos (map), near-miss words (edit distance
  ≤ 1 against a built-in word list, only when unambiguous), preserves whitespace/punctuation,
  skips inline/fenced code between backticks, URLs, paths, `@` tokens, CamelCase/underscore
  identifiers and contractions. **Undo fix** restores the exact previous draft and disappears as
  soon as the draft is edited or sent.
- **Next** chip row under the message pill: up to three suggested next messages/actions.
  - Trigger: session/last-message/draft key changes (debounced 550 ms for non-empty drafts,
    immediate when the draft is empty or a turn ends).
  - Gateway: RPC `composer.suggest {session_id, draft}`; parses `suggestions` or `items`
    (strings or `{text|prompt|suggestion|label|action}`), max 3. A missing method or error
    silently keeps the local list.
  - Fallback: `composer_assist::local_suggestions` inspects the last message — failures/errors →
    "Run the tests", "Fix the failing test", "Show the full error"; questions → "Yes, go ahead" /
    "No, keep it as is" / "Explain the options"; commit/git diffs → "Commit and push" / "Show the
    diff" / "Run the tests"; plans → "Start implementing" / "Refine the plan" / "Run the tests";
    otherwise "Continue" / "Run the tests" / "Commit and push".
  - Clicking a suggestion fills the draft input (does not auto-send) and clears the chip row.

## Media tools — current Rust side (item 4 prep)

What exists in this repo today:

- **Attachments (input media)** — `src/composer.rs`: image → `image.attach_bytes`, PDF →
  `pdf.attach`, audio/video → `media.attach_bytes`, other → `file.attach`; remove with
  `image.detach`; 20 MB cap per file.
- **Dictation** — `src/voice.rs`: Android `RecognizerIntent` dialog, appends text to the composer.
  Desktop has no speech recogniser and says so.
- **Speech output** — `src/voice.rs`: Android `TextToSpeech` on the phone; desktop uses gateway
  `voice.tts {text}` only when the gateway is on this machine; `voice.tts {stop:true}` stops it.
- **Tool cards** — `src/toolcards.rs`: media tools (`image_generate`, `generate_image`,
  `generate_video`, `video_generate`, `transcribe`, `audio_transcribe`, `tts`, `text_to_speech`,
  and any `media.*` tool) now render with the Media glyph. Tool start/complete, argument
  summaries and error detection are generic for these names.
- **Artifact detection** — `src/library.rs`: `is_producer_tool` treats `generate`/`generation`/
  `render`/`save`/`speech`/`tts`/`write` segments as artifact producers, and strong keys include
  `generated_image`, `generated_url`, `generated_path`, `media_tag`, `artifact_image`, etc. So
  gateway results that return image/video/audio paths or URLs are picked up as artifacts.
- **Model catalog** — `src/composer.rs` now parses capability flags/modalities and filters the
  Model dropdown by Chat/Vision/Image/Video/Audio/Embeddings/Code. Gemini, Imagen and Veo models
  from `model.options` (for example under the `gemini-cli` provider) show up in their capability
  filters and can be selected per session.

What is missing (needs a gateway/tool contract, not invented here):

- No dedicated `media.*` RPC calls are made by the client; generation, transcription and TTS run
  as gateway agent tools (`media.*`, Gemini/Imagen/Veo provider tools) invoked by the chat turn, not
  by a local composer action. There is no client-side "generate image/video/transcribe" form yet.
- Gateway `model.options` (`hermes_cli/inventory.py::_apply_capabilities`) currently emits
  `fast` / `reasoning` / `can_disable_reasoning` and routing flags, not modality flags. The client's
  name fallback fills Vision/Image/Video/Audio/Embeddings/Code today; when the gateway adds the
  capability keys above the chips become server-driven with no client change.
- Generated image/video/audio results are not rendered inline in the transcript (no image widget or
  audio/video player for media tool results); they appear as tool cards and artifact links.
- No in-chat transcription of attached audio on desktop (`voice.record` records the PC mic and
  `voice.tts` plays on PC speakers; there is no gateway "transcribe this audio file" method wired
  here). Attached audio rides `media.attach_bytes` and is understood by whichever model supports
  audio.

## Tests

`src/composer.rs`:
- `agent_mode_state_and_wire` — mode normalization, labels, prompt.submit wire.
- `style_state_and_wire` — style normalization/labels, `session.style` SET params, prompt.submit
  `style`/`custom_style`, info/resume parsing, missing-RPC fallback detection.
- `style_hints_cover_every_style` — every style has a label/hint and round-trips.
- `model_capability_filter` — JSON boolean flags, modality arrays, name-family fallback, available
  chip filtering, capability + search filtering, explicit-false precedence.

`src/toolcards.rs`: `glyphs_follow_official_mapping` now covers media tool glyphs.
