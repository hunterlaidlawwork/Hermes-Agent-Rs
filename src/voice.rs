//! Voice: dictation (mic -> text) and speech output. WORKER-OWNED FILE (see WORKERS.md).
//! Phone: Android's recogniser dialog (RecognizerIntent) for dictation, Android TextToSpeech for speech.
//! The gateway has no "transcribe this audio" method (`voice.record` records the PC's mic, `voice.tts`
//! plays on the PC's speakers), so the phone does both on-device. Desktop: speech goes to the gateway
//! `voice.tts` only when the gateway is on this machine; dictation is not offered (honest status).
use super::*;
use std::sync::mpsc::Receiver;

#[derive(Default)]
pub(crate) struct State {
    pub(crate) listening: bool,
    dictation: Option<Receiver<Option<String>>>,
    tts_rx: Option<Answer>,
}

fn gateway_is_local(base: &str) -> bool {
    let b = base.trim().to_ascii_lowercase();
    let host = b
        .split("://")
        .last()
        .unwrap_or("")
        .split(['/', ':'])
        .next()
        .unwrap_or("");
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

/// Appends dictated text to existing input with one space between.
fn append_text(input: &mut String, text: &str) {
    let t = text.trim();
    if t.is_empty() {
        return;
    }
    if !input.is_empty() && !input.ends_with(char::is_whitespace) {
        input.push(' ');
    }
    input.push_str(t);
}

impl HermesApp {
    /// Starts dictation. Recognised text is appended to `self.input` by `voice_poll`.
    /// A second tap while the dialog is open does nothing (the system dialog owns the mic).
    pub(crate) fn voice_toggle(&mut self) {
        if self.voice.listening {
            self.status = "Listening: speak in the system dialog, or close it to cancel.".into();
            return;
        }
        if !cfg!(target_os = "android") {
            self.status =
                "Failed: dictation needs the Android app (no speech recogniser on desktop).".into();
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(android::dictate());
            ctx.request_repaint();
        });
        self.voice.dictation = Some(rx);
        self.voice.listening = true;
        self.status = "Listening...".into();
    }

    /// Call once per frame (the shell or composer): moves finished dictation into the input box
    /// and reports a failed read-aloud. Cheap when idle.
    pub(crate) fn voice_poll(&mut self) {
        if let Some(rx) = &self.voice.dictation {
            if let Ok(r) = rx.try_recv() {
                self.voice.dictation = None;
                self.voice.listening = false;
                match r {
                    Some(t) => {
                        append_text(&mut self.input, &t);
                        self.status = String::new();
                    }
                    None => {
                        let e = android::last_error();
                        self.status = if e.is_empty() {
                            "Dictation cancelled.".into()
                        } else {
                            format!("Failed: {e}")
                        };
                    }
                }
            }
        }
        if let Some(rx) = &self.voice.tts_rx {
            if let Ok(r) = rx.try_recv() {
                self.voice.tts_rx = None;
                if let Err(e) = r {
                    self.status = format!("Failed: read aloud: {e}");
                }
            }
        }
    }

    /// Speaks text aloud: Android TextToSpeech on the phone, gateway `voice.tts {text}` on desktop
    /// when the gateway is local. Empty text or a remote gateway on desktop says why instead of staying silent.
    pub(crate) fn voice_speak(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if cfg!(target_os = "android") {
            if !android::speak(text) {
                self.status = format!("Failed: {}", android::last_error());
            }
            return;
        }
        if !gateway_is_local(&self.settings.base_url) {
            self.status =
                "Failed: read aloud on desktop only works with a gateway on this machine.".into();
            return;
        }
        match &self.client {
            Some(c) => self.voice.tts_rx = Some(c.call("voice.tts", json!({ "text": text }))),
            None => self.status = "Failed: not connected, cannot read aloud.".into(),
        }
    }

    /// Stops speech output (phone: TextToSpeech.stop, desktop: `voice.tts {stop:true}`).
    pub(crate) fn voice_stop_speaking(&mut self) {
        if cfg!(target_os = "android") {
            android::stop_speaking();
        } else if let (true, Some(c)) = (gateway_is_local(&self.settings.base_url), &self.client) {
            self.voice.tts_rx = Some(c.call("voice.tts", json!({ "stop": true })));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_gateway_detection() {
        assert!(gateway_is_local("http://127.0.0.1:9120"));
        assert!(gateway_is_local("localhost:9120"));
        assert!(!gateway_is_local("http://192.168.1.5:9120"));
        assert!(!gateway_is_local("https://localhost.evil.com"));
    }

    #[test]
    fn append_joins_with_one_space() {
        let mut s = String::from("hello");
        append_text(&mut s, "  world ");
        assert_eq!(s, "hello world");
        append_text(&mut s, "");
        assert_eq!(s, "hello world");
        let mut e = String::new();
        append_text(&mut e, "x");
        assert_eq!(e, "x");
    }
}
