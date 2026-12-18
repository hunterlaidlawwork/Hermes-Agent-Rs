//! Voice: dictation (mic -> text) and speech output. WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//!
//! Android dictation uses the system speech-recogniser dialog (`RecognizerIntent.ACTION_RECOGNIZE_SPEECH`
//! through `android::stt_start`): the recogniser app records, we only receive text, so no RECORD_AUDIO
//! grant of our own is needed. Android speech output is `TextToSpeech` via `android::speak`.
//! Desktop dictation is not available: the gateway has no upload-transcription RPC, and its
//! `voice.record` captures on the gateway host's microphone (transcripts arrive as `voice.transcript`
//! events, which this module cannot subscribe to). Desktop speech output calls the gateway's
//! `voice.tts {text}` when connected, which speaks on the gateway host.

// The composer calls voice_toggle / voice_speak / voice_poll once it lands; nothing calls them yet.
#![allow(dead_code)]

use super::*;

#[derive(Default)]
pub(crate) struct State {
    pub(crate) listening: bool,
    /// reply of the desktop `voice.tts` call while an utterance is in flight
    pub(crate) speak_rx: Option<Answer>,
}

impl HermesApp {
    /// Starts/stops dictation. Recognised text is appended to `self.input` by `voice_poll`.
    ///
    /// Call `voice_poll()` once per frame (composer_ui / update) so the result lands without
    /// another click: the recogniser is a separate dialog and reports asynchronously.
    pub(crate) fn voice_toggle(&mut self) {
        #[cfg(target_os = "android")]
        {
            let was_listening = self.voice.listening;
            self.voice_poll();
            if self.voice.listening {
                // the system dialog is still open; nothing to cancel over JNI, keep waiting
                self.status = "Listening…".into();
                self.ctx
                    .request_repaint_after(std::time::Duration::from_millis(150));
                return;
            }
            if was_listening {
                // the click landed after the result arrived: this polled the text in, don't re-open
                return;
            }
            if android::stt_start("") {
                self.voice.listening = true;
                self.status = "Listening…".into();
                self.ctx
                    .request_repaint_after(std::time::Duration::from_millis(150));
            } else {
                self.status = "Failed: no speech recogniser on this device".into();
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            self.status = "Dictation needs Android: it uses the phone's speech recogniser.".into();
        }
    }

    /// Polls dictation and pending speech calls; cheap enough to call every frame.
    pub(crate) fn voice_poll(&mut self) {
        if let Some(rx) = &self.voice.speak_rx {
            if let Ok(r) = rx.try_recv() {
                self.voice.speak_rx = None;
                if let Err(e) = r {
                    self.status = format!("Failed: speech: {e}");
                }
            }
        }
        if !self.voice.listening {
            return;
        }
        match android::stt_poll() {
            android::Stt::Done(text) => {
                self.voice.listening = false;
                let t = text.trim();
                if !t.is_empty() {
                    if !self.input.is_empty() && !self.input.ends_with([' ', '\n']) {
                        self.input.push(' ');
                    }
                    self.input.push_str(t);
                }
                if self.status == "Listening…" {
                    self.status.clear();
                }
            }
            android::Stt::Failed(e) => {
                self.voice.listening = false;
                if e == "cancelled" {
                    if self.status == "Listening…" {
                        self.status.clear();
                    }
                } else {
                    self.status = format!("Failed: dictation: {e}");
                }
            }
            android::Stt::Pending => {
                // the dialog is open: repaint soon to pick up the result
                self.ctx
                    .request_repaint_after(std::time::Duration::from_millis(150));
            }
            android::Stt::Idle => {
                // the dialog was never launched (idle from the start): do not stay stuck on "Listening…"
                self.voice.listening = false;
                if self.status == "Listening…" {
                    self.status.clear();
                }
            }
        }
    }

    /// Speaks text aloud: Android TextToSpeech, or the gateway's `voice.tts {text}` on desktop.
    pub(crate) fn voice_speak(&mut self, text: &str) {
        let t = text.trim();
        if t.is_empty() {
            return;
        }
        #[cfg(target_os = "android")]
        {
            if !android::speak(t) {
                self.status = "Failed: speech output is unavailable".into();
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            match &self.client {
                Some(c) => {
                    self.voice.speak_rx =
                        Some(c.call("voice.tts", serde_json::json!({ "text": t })))
                }
                None => self.status = "Failed: speech needs a gateway connection".into(),
            }
        }
    }
}
