//! Protocol smoke test: `probe <base-url> <token> [prompt]` — connects, creates a session,
//! submits one prompt and prints events until message.complete.
use std::time::{Duration, Instant};

use hermes_mobile::rpc::{ws_url, Client, Incoming};
use serde_json::json;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (base, token) = (&a[1], &a[2]);
    let prompt = a
        .get(3)
        .cloned()
        .unwrap_or_else(|| "Reply with exactly: pong".into());
    let (c, rx) = Client::connect(&ws_url(base, token), || {}).expect("connect");
    let created = c
        .call_wait("session.create", json!({}), Duration::from_secs(60))
        .expect("session.create");
    let sid = created["session_id"]
        .as_str()
        .or(created["id"].as_str())
        .unwrap_or("")
        .to_string();
    println!(
        "session.create -> {}",
        created.to_string().chars().take(900).collect::<String>()
    );
    println!("sid = {sid:?}");
    let r = c.call_wait("prompt.submit", json!({"session_id": sid, "text": prompt, "submission_id": format!("probe-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())}), Duration::from_secs(60));
    println!("prompt.submit -> {r:?}");
    let start = Instant::now();
    let mut text = String::new();
    while start.elapsed() < Duration::from_secs(180) {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Incoming::Event(t, _s, p)) => {
                if t == "message.delta" {
                    text.push_str(p["text"].as_str().unwrap_or(""));
                } else {
                    println!(
                        "event {t} {}",
                        p.to_string().chars().take(160).collect::<String>()
                    );
                }
                if t == "message.complete" || t == "error" {
                    break;
                }
            }
            Ok(Incoming::Request(id, m, _)) => {
                println!("server request {m} (id {id})");
            }
            Ok(Incoming::Closed(r)) => {
                println!("closed {r}");
                break;
            }
            Err(_) => {}
        }
    }
    println!("streamed text: {text:?}");
}
