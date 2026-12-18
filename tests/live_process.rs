use futures::{SinkExt, StreamExt};
use nostr::prelude::*;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader}, net::TcpListener, process::{Child, Command}, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};
const AUTHOR: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
fn note(text: &str, time: u64) -> Value {
    let keys = Keys::new(SecretKey::from_hex(&format!("{:064x}", 1)).unwrap());
    serde_json::to_value(EventBuilder::new(Kind::TextNote, text).custom_created_at(Timestamp::from_secs(time)).finalize(&keys).unwrap()).unwrap()
}
fn command(urls: &[String]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_applecider-cli"));
    c.args(["req", "--live", "--author", AUTHOR, "--kind", "1", "--limit", "2", "--timeout-ms", "200"])
        .args(urls).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    c
}
async fn finish(mut child: Child, stop: &[u8]) -> (i32, Vec<Value>) {
    if !stop.is_empty() { child.stdin.as_mut().unwrap().write_all(stop).await.unwrap(); }
    child.stdin.take();
    let output = timeout(Duration::from_secs(4), child.wait_with_output()).await.unwrap().unwrap();
    let rows = String::from_utf8(output.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    (output.status.code().unwrap(), rows)
}
async fn peer(mode: &'static str, events: Vec<Value>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (tcp, _) = timeout(Duration::from_secs(3), listener.accept()).await.unwrap().unwrap();
        let mut ws = accept_async(tcp).await.unwrap();
        let req: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(req[0], "REQ");
        assert_eq!(req[2], json!({"authors":[AUTHOR], "kinds":[1], "limit":2}));
        let id = req[1].as_str().unwrap();
        if mode != "silent" {
            ws.send(Message::text(json!(["EOSE", id]).to_string())).await.unwrap();
            for e in events { ws.send(Message::text(json!(["EVENT", id, e]).to_string())).await.unwrap(); }
            if mode == "closed" { ws.send(Message::text(json!(["CLOSED", id, "no\u{1b}[31m"]).to_string())).await.unwrap(); }
            if mode == "disconnect" { ws.close(None).await.unwrap(); }
        }
        timeout(Duration::from_secs(3), async {
            while let Some(msg) = ws.next().await {
                match msg {
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(Message::Text(t)) => { let v: Value = serde_json::from_str(&t).unwrap(); assert_eq!(v[0], "CLOSE", "no retries"); }
                    _ => {}
                }
            }
        }).await.expect("socket teardown");
        assert!(timeout(Duration::from_millis(50), listener.accept()).await.is_err(), "no reconnect");
    });
    (url, task)
}
#[tokio::test]
async fn post_eose_window_flushes_before_stop_and_final_sources_match() {
    let event = note("after EOSE", 10);
    let (url, peer) = peer("live", vec![event.clone(), event.clone()]).await;
    let mut child = command(std::slice::from_ref(&url)).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    timeout(Duration::from_secs(2), async {
        loop {
            let row: Value = serde_json::from_str(&lines.next_line().await.unwrap().expect("live JSONL")).unwrap();
            if row["type"] == "snapshot" && row["events"].as_array().is_some_and(|v| !v.is_empty()) {
                assert_eq!(row["events"], json!([event])); break;
            }
        }
    }).await.unwrap();
    child.stdin.as_mut().unwrap().write_all(b"stop\n").await.unwrap();
    child.stdin.take();
    let mut rows = Vec::new();
    while let Some(line) = timeout(Duration::from_secs(3), lines.next_line()).await.unwrap().unwrap() { rows.push(serde_json::from_str::<Value>(&line).unwrap()); }
    assert_eq!(timeout(Duration::from_secs(3), child.wait()).await.unwrap().unwrap().code(), Some(0));
    peer.await.unwrap();
    let final_event = rows.iter().find(|r| r["type"] == "event").unwrap();
    assert_eq!(final_event["event"], event);
    assert_eq!(final_event["sources"], json!([url]));
    assert_eq!(rows.last().unwrap()["type"], "stopped");
}
#[tokio::test]
async fn silent_source_times_out_while_post_eose_sibling_remains_live() {
    let (live, a) = peer("live", vec![note("live", 2)]).await;
    let (silent, b) = peer("silent", vec![]).await;
    let mut child = command(&[live.clone(), silent.clone()]).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    timeout(Duration::from_secs(2), async {
        loop {
            let r: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            if r["relay"] == silent && r["end"] == "timeout" { assert_eq!(r["terminal"], true); break; }
        }
    }).await.unwrap();
    assert!(child.try_wait().unwrap().is_none());
    child.stdin.as_mut().unwrap().write_all(b"stop\n").await.unwrap();
    let mut rows = Vec::new();
    while let Some(line) = timeout(Duration::from_secs(3), lines.next_line()).await.unwrap().unwrap() { rows.push(serde_json::from_str::<Value>(&line).unwrap()); }
    assert_eq!(child.wait().await.unwrap().code(), Some(1));
    assert!(rows.iter().any(|r| r["relay"] == live && r["clean"] == true && r["terminal"] == true));
    a.await.unwrap(); b.await.unwrap();
}
#[tokio::test]
async fn eof_dirty_frames_closed_disconnect_and_initial_stop() {
    for mode in ["live", "closed", "disconnect", "silent"] {
        let valid = note("verified", 3);
        let mut forged = valid.clone(); forged["content"] = json!("forged");
        let mut unmatched = valid.clone(); unmatched["kind"] = json!(2);
        let (url, p) = peer(mode, vec![valid, forged, unmatched, json!({})]).await;
        let mut child = command(&[url]).spawn().unwrap();
        // Await source evidence before EOF, no wall-clock sleep as readiness.
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(2), async {
            while let Some(line) = lines.next_line().await.unwrap() {
                let r: Value = serde_json::from_str(&line).unwrap();
                if r["type"] == "relay" && (r["undecodable"] == 1 || r["terminal"] == true) { break; }
            }
        }).await.unwrap();
        child.stdin.take();
        let mut final_rows = Vec::new();
        while let Some(line) = timeout(Duration::from_secs(3), lines.next_line()).await.unwrap().unwrap() { final_rows.push(serde_json::from_str::<Value>(&line).unwrap()); }
        assert_eq!(child.wait().await.unwrap().code(), Some(1));
        assert_eq!(final_rows.last().unwrap()["type"], "stopped");
        p.await.unwrap();
    }
}
#[tokio::test]
async fn live_usage_and_bounded_invalid_stdin() {
    let output = command(&["ws://example.com:123/".into()]).output().await.unwrap();
    assert_eq!(output.status.code(), Some(2));
    let (url, p) = peer("live", vec![]).await;
    let mut child = command(&[url]).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    timeout(Duration::from_secs(2), lines.next_line()).await.unwrap().unwrap().unwrap();
    let (code, _) = finish(child, b"secret long invalid input\n").await;
    assert_eq!(code, 1);
    p.await.unwrap();
}
