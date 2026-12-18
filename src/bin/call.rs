//! `call <base> <token> <method> [json-params]` — prints the raw result of one RPC call.
use std::time::Duration;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: call <base> <token> <method> [json]");
        std::process::exit(2);
    }
    let params = a
        .get(4)
        .map(|s| serde_json::from_str(s).expect("params must be JSON"))
        .unwrap_or(serde_json::json!({}));
    let (c, _rx) =
        hermes_mobile::rpc::Client::connect(&hermes_mobile::rpc::ws_url(&a[1], &a[2]), || {})
            .expect("connect");
    let mut params = params;
    // CALL_SESSION=1 opens a throwaway session first and injects its id, for session-scoped methods.
    if std::env::var_os("CALL_SESSION").is_some() {
        let s = c
            .call_wait(
                "session.create",
                serde_json::json!({}),
                Duration::from_secs(60),
            )
            .expect("session.create");
        params["session_id"] = s["session_id"].clone();
    }
    match c.call_wait(&a[3], params, Duration::from_secs(60)) {
        Ok(v) => println!("{}", serde_json::to_string(&v).unwrap()),
        Err(e) => println!("ERR {e}"),
    }
}
