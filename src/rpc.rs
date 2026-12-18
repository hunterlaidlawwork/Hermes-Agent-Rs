//! Hermes native session protocol: newline-delimited JSON-RPC 2.0 over `/api/ws`, the same
//! transport the official Desktop and phone apps use. Auth is the deployment session token
//! (`HERMES_DASHBOARD_SESSION_TOKEN`) passed as `?token=` on the upgrade.

use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// Everything the UI thread can receive from the socket.
#[derive(Debug)]
pub enum Incoming {
    /// `method: "event"` notification: (type, session_id, payload).
    Event(String, String, Value),
    /// A server->client request we must answer (approval, clarify, …): (id, method, params).
    Request(Value, String, Value),
    Closed(String),
}

type Pending = Arc<Mutex<HashMap<u64, Sender<Result<Value, String>>>>>;

#[derive(Clone)]
pub struct Client {
    out: Sender<String>,
    pending: Pending,
    next_id: Arc<AtomicU64>,
}

/// `base` is `http(s)://host[:port]`; it is rewritten to `ws(s)://…/api/ws?token=…`.
pub fn ws_url(base: &str, token: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        format!("ws://{base}")
    };
    format!("{ws}/api/ws?token={}", urlencode(token))
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl Client {
    /// Connects and spawns the socket thread. `wake` is called after each inbound frame so the
    /// UI repaints without polling.
    pub fn connect(
        url: &str,
        wake: impl Fn() + Send + 'static,
    ) -> Result<(Client, Receiver<Incoming>), String> {
        let (mut ws, _resp) = tungstenite::connect(url).map_err(|e| format!("connect: {e}"))?;
        set_read_timeout(&mut ws);
        let (in_tx, in_rx) = channel();
        let (out_tx, out_rx) = channel::<String>();
        let pending: Pending = Arc::default();
        let client = Client {
            out: out_tx,
            pending: pending.clone(),
            next_id: Arc::new(AtomicU64::new(1)),
        };

        std::thread::spawn(move || {
            let reason = loop {
                // Drain outbound first so sends never wait on a quiet socket.
                while let Ok(line) = out_rx.try_recv() {
                    let r = ws.send(Message::text(line));
                    if std::env::var_os("HERMES_RPC_DEBUG").is_some() {
                        eprintln!(">> sent {r:?}");
                    }
                    if r.is_err() {
                        break;
                    }
                }
                match ws.read() {
                    Ok(Message::Binary(b)) => {
                        if std::env::var_os("HERMES_RPC_DEBUG").is_some() {
                            eprintln!("<< binary {} bytes", b.len());
                        }
                    }
                    Ok(Message::Text(t)) => {
                        if std::env::var_os("HERMES_RPC_DEBUG").is_some() {
                            eprintln!("<< {}", t.chars().take(300).collect::<String>());
                        }
                        for line in t.lines().filter(|l| !l.trim().is_empty()) {
                            dispatch(line, &pending, &in_tx);
                        }
                        wake();
                    }
                    Ok(Message::Close(f)) => break format!("closed: {f:?}"),
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e))
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(e) => break format!("socket: {e}"),
                }
            };
            for (_, tx) in pending.lock().unwrap().drain() {
                let _ = tx.send(Err(reason.clone()));
            }
            let _ = in_tx.send(Incoming::Closed(reason));
            wake();
        });
        Ok((client, in_rx))
    }

    /// Fire a request; the answer arrives on the returned receiver.
    pub fn call(&self, method: &str, params: Value) -> Receiver<Result<Value, String>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let _ = self.out.send(frame.to_string());
        rx
    }

    /// Blocking convenience for worker threads.
    pub fn call_wait(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.call(method, params)
            .recv_timeout(timeout)
            .map_err(|_| format!("{method}: timed out"))?
    }

    pub fn respond(&self, id: Value, result: Value) {
        let _ = self
            .out
            .send(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string());
    }
}

fn set_read_timeout(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>) {
    // Short read timeout = the socket thread wakes often enough to flush outbound frames.
    let t = Some(Duration::from_millis(50));
    match ws.get_mut() {
        MaybeTlsStream::Plain(s) => {
            let _ = s.set_read_timeout(t);
        }
        MaybeTlsStream::Rustls(s) => {
            let _ = s.get_mut().set_read_timeout(t);
        }
        _ => {}
    }
}

fn dispatch(line: &str, pending: &Pending, in_tx: &Sender<Incoming>) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if let Some(method) = v["method"].as_str() {
        if method == "event" {
            let p = &v["params"];
            let _ = in_tx.send(Incoming::Event(
                p["type"].as_str().unwrap_or("").into(),
                p["session_id"].as_str().unwrap_or("").into(),
                p["payload"].clone(),
            ));
        } else if !v["id"].is_null() {
            let _ = in_tx.send(Incoming::Request(
                v["id"].clone(),
                method.into(),
                v["params"].clone(),
            ));
        }
        return;
    }
    if let Some(id) = v["id"].as_u64() {
        if let Some(tx) = pending.lock().unwrap().remove(&id) {
            let r = if v["error"].is_null() {
                Ok(v["result"].clone())
            } else {
                Err(format!(
                    "{} {} {}",
                    v["error"]["code"],
                    v["error"]["message"].as_str().unwrap_or(""),
                    v["error"]["data"]
                ))
            };
            let _ = tx.send(r);
        }
    }
}
