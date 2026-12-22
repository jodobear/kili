use futures::{SinkExt, StreamExt};
use nostr::prelude::*;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, net::TcpListener, process::Command, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};

const AUTHOR: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
fn note(content: &str, time: u64) -> Value {
    let keys = Keys::new(SecretKey::from_hex(&format!("{:064x}", 1)).unwrap());
    let event = EventBuilder::new(Kind::TextNote, content)
        .custom_created_at(Timestamp::from_secs(time))
        .finalize(&keys)
        .unwrap();
    serde_json::to_value(event).unwrap()
}
fn args(urls: &[String], limit: usize) -> Vec<String> {
    let mut a: Vec<String> = ["req", "--author", AUTHOR, "--kind", "1", "--limit"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    a.extend([limit.to_string(), "--timeout-ms".into(), "300".into()]);
    a.extend_from_slice(urls);
    a
}
fn command(a: &[String]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kili"));
    cmd.args(a)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}
async fn run(a: Vec<String>) -> (i32, Vec<Value>, String) {
    let out = timeout(Duration::from_secs(5), command(&a).output())
        .await
        .unwrap()
        .unwrap();
    let records = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    (
        out.status.code().unwrap(),
        records,
        String::from_utf8(out.stderr).unwrap(),
    )
}

// Owned independent socket peer. Immediate replies, checked REQ and observed teardown.
// end: eose, closed, silent or disconnect.
async fn peer(events: Vec<Value>, end: &'static str) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (stream, _) = timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let request = timeout(Duration::from_secs(3), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let req: Value = serde_json::from_str(request.to_text().unwrap()).unwrap();
        assert_eq!(req[0], "REQ");
        assert_eq!(req[2]["authors"], json!([AUTHOR]));
        assert_eq!(req[2]["kinds"], json!([1]));
        let id = req[1].as_str().unwrap();
        for event in events {
            ws.send(Message::text(json!(["EVENT", id, event]).to_string()))
                .await
                .unwrap();
        }
        match end {
            "eose" => ws
                .send(Message::text(json!(["EOSE", id]).to_string()))
                .await
                .unwrap(),
            "closed" => ws
                .send(Message::text(
                    json!(["CLOSED", id, "no\u{1b}[31m"]).to_string(),
                ))
                .await
                .unwrap(),
            "controls" => ws
                .send(Message::text(json!(["CLOSED", id, CONTROLS]).to_string()))
                .await
                .unwrap(),
            "disconnect" => {
                ws.close(None).await.unwrap();
                return;
            }
            "silent" => {}
            _ => panic!("unknown peer mode"),
        }
        timeout(Duration::from_secs(3), async {
            while let Some(frame) = ws.next().await {
                match frame {
                    Ok(Message::Close(_)) | Err(_) => return,
                    Ok(_) => {}
                }
            }
        })
        .await
        .expect("client must close socket");
    });
    (url, task)
}

#[tokio::test]
async fn immediate_signed_event_and_empty_eose() {
    for events in [vec![note("hello", 10)], vec![]] {
        let (url, task) = peer(events.clone(), "eose").await;
        let (code, rows, stderr) = run(args(std::slice::from_ref(&url), 10)).await;
        task.await.unwrap();
        assert_eq!(code, 0, "{stderr}");
        assert_eq!(rows.len(), events.len() + 1);
        if !events.is_empty() {
            assert_eq!(rows[0]["event"], events[0]);
            assert_eq!(rows[0]["sources"], json!([url]));
        }
        assert_eq!(rows.last().unwrap()["end"], "eose");
        assert_eq!(rows.last().unwrap()["coverage"], "unknown");
    }
}

#[tokio::test]
async fn dedup_order_ties_and_limit_after_filtering() {
    let a = note("a", 10);
    let b = note("b", 10);
    let old = note("old", 9);
    let mut newer = [a.clone(), b.clone()];
    newer.sort_by_key(|e| e["id"].as_str().unwrap().to_owned());
    let (u1, t1) = peer(vec![old.clone(), b.clone(), a.clone(), a.clone()], "eose").await;
    let (u2, t2) = peer(vec![a, b, old], "eose").await;
    let (code, rows, _) = run(args(&[u1.clone(), u2.clone()], 2)).await;
    t1.await.unwrap();
    t2.await.unwrap();
    assert_eq!(code, 0);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["event"], newer[0]);
    assert_eq!(rows[1]["event"], newer[1]);
    let mut sources = vec![u1, u2];
    sources.sort();
    assert_eq!(rows[0]["sources"], json!(sources));
    assert_eq!(rows[1]["sources"], json!(sources));
}

#[tokio::test]
async fn forged_unmatched_undecodable_stay_dirty_after_eose() {
    let valid = note("valid", 8);
    let mut forged = valid.clone();
    forged["content"] = json!("forged");
    let mut wrong_author = valid.clone();
    wrong_author["pubkey"] = json!("0".repeat(64));
    let mut wrong_kind = valid.clone();
    wrong_kind["kind"] = json!(2);
    let (url, task) = peer(
        vec![forged, wrong_author, wrong_kind, json!({}), valid.clone()],
        "eose",
    )
    .await;
    let (code, rows, stderr) = run(args(&[url], 1)).await;
    task.await.unwrap();
    assert_eq!(code, 1);
    assert_eq!(rows[0]["event"], valid);
    let r = rows.last().unwrap();
    assert_eq!(r["end"], "eose");
    assert_eq!(r["clean"], false);
    assert_eq!(r["accepted"], 1);
    assert_eq!(r["invalid"], 1);
    assert_eq!(r["unmatched"], 2);
    assert_eq!(r["undecodable"], 1);
    assert!(!stderr.contains('\u{1b}'));
}

#[tokio::test]
async fn two_sources_one_silent_preserve_clean_evidence() {
    let valid = note("partial", 7);
    let (u1, t1) = peer(vec![valid.clone()], "eose").await;
    let (u2, t2) = peer(vec![], "silent").await;
    let (code, rows, _) = run(args(&[u1.clone(), u2], 10)).await;
    t1.await.unwrap();
    t2.await.unwrap();
    assert_eq!(code, 1);
    assert_eq!(rows[0]["event"], valid);
    assert_eq!(rows[0]["sources"], json!([u1]));
    assert_eq!(rows[1]["end"], "eose");
    assert_eq!(rows[1]["clean"], true);
    assert_eq!(rows[2]["end"], "timeout");
    assert_eq!(rows[2]["clean"], false);
}

#[tokio::test]
async fn closed_and_disconnect_are_distinct_failures() {
    for (end, expected) in [("closed", "closed"), ("disconnect", "failure")] {
        let (url, task) = peer(vec![note("retained", 1)], end).await;
        let (code, rows, stderr) = run(args(&[url], 2)).await;
        task.await.unwrap();
        assert_eq!(code, 1);
        assert_eq!(rows[0]["type"], "event");
        assert_eq!(rows[1]["end"], expected);
        assert!(!stderr.contains('\u{1b}'));
    }
}

#[tokio::test]
async fn usage_rejected_before_any_contact() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let good = args(std::slice::from_ref(&url), 1);
    let mut bad = Vec::new();
    for (index, value) in [
        (1, "--unknown"),
        (2, "bad"),
        (4, "65536"),
        (4, "-1"),
        (6, "0"),
        (6, "1001"),
        (6, "1.0"),
        (8, "0"),
        (8, "60001"),
    ] {
        let mut a = good.clone();
        a[index] = value.into();
        bad.push(a);
    }
    for destination in [
        "ws://localhost:80/",
        "wss://127.0.0.1:80/",
        "ws://127.0.0.1:80/path",
        "ws://user@127.0.0.1:80/",
        "ws://127.0.0.1:80/?x=1",
        "ws://127.1:80/",
        "ws://127.0.0.1:0/",
    ] {
        let mut a = good.clone();
        a.push(destination.into());
        bad.push(a);
    }
    let mut duplicate = good.clone();
    duplicate.extend(["--limit".into(), "1".into()]);
    bad.push(duplicate);
    for verb in ["req", "fetch", "count", "profile"] {
        let mut base = args(&[], 1);
        base[0] = verb.into();
        if verb == "profile" {
            base.drain(3..7);
        }
        let grant = [
            "--public-read".to_owned(),
            "wss://first.example.org/".to_owned(),
        ];
        let mut mixed = base.clone();
        mixed.push(url.clone());
        mixed.extend(grant.clone());
        bad.push(mixed);
        base.extend(grant);
        base.push(url.clone());
        bad.push(base);
    }
    let mut duplicate = good.clone();
    duplicate.push(url);
    bad.push(duplicate);
    bad.push(vec!["req".into()]);
    for a in bad {
        let (code, rows, stderr) = run(a).await;
        assert_eq!(code, 2, "{stderr}");
        assert!(rows.is_empty());
    }
    assert!(
        timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
}

#[path = "support/help.rs"]
mod help;

#[tokio::test]
async fn broken_stdout_exits_and_releases_peer() {
    let (url, task) = peer(vec![note("broken", 1)], "eose").await;
    let mut child = command(&args(&[url], 1)).spawn().unwrap();
    drop(child.stdout.take());
    let mut stderr = child.stderr.take().unwrap();
    let drain = tokio::spawn(async move {
        let mut b = Vec::new();
        stderr.read_to_end(&mut b).await.unwrap();
    });
    let status = timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(!status.success());
    drain.await.unwrap();
    task.await.unwrap();
}

#[tokio::test]
async fn redirect_never_contacts_destination() {
    use tokio::io::AsyncWriteExt;
    let destination = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", redirect.local_addr().unwrap());
    let location = format!("ws://{}/", destination.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = redirect.accept().await.unwrap();
        let mut request = [0; 4096];
        assert!(socket.read(&mut request).await.unwrap() > 0);
        socket
            .write_all(
                format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
    });
    let (code, rows, _) = run(args(&[url], 1)).await;
    task.await.unwrap();
    assert_eq!(code, 1);
    assert_eq!(rows[0]["end"], "failure");
    assert!(
        timeout(Duration::from_millis(50), destination.accept())
            .await
            .is_err()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn sigint_stops_active_request_and_exits() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(socket).await.unwrap();
        ws.next().await.unwrap().unwrap();
        ready_tx.send(()).unwrap();
        timeout(Duration::from_secs(3), async {
            while let Some(message) = ws.next().await {
                if matches!(message, Ok(Message::Close(_)) | Err(_)) {
                    return;
                }
            }
        })
        .await
        .expect("SIGINT socket cleanup");
    });
    let mut a = args(&[url], 1);
    a[8] = "60000".into();
    let child = command(&a).spawn().unwrap();
    timeout(Duration::from_secs(3), ready_rx)
        .await
        .unwrap()
        .unwrap();
    let status = Command::new("kill")
        .args(["-INT", &child.id().unwrap().to_string()])
        .status()
        .await
        .unwrap();
    assert!(status.success());
    let out = timeout(Duration::from_secs(3), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("interrupted")
    );
    peer.await.unwrap();
}

const CONTROLS: &str =
    "literal \\u007f \\n \\u001b ESC\u{1b} DEL\u{7f} C1\u{80}\u{85}\u{9b}\u{9f} café 雪 🦀";
fn controlled_note() -> Value {
    let keys = Keys::new(SecretKey::from_hex(&format!("{:064x}", 1)).unwrap());
    serde_json::to_value(
        EventBuilder::new(Kind::TextNote, CONTROLS)
            .tags([Tag::parse(["t", CONTROLS]).unwrap()])
            .custom_created_at(Timestamp::from_secs(10))
            .finalize(&keys)
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn controls_escape_on_wire_without_changing_signed_events_or_reasons() {
    for end in ["eose", "controls"] {
        let event = controlled_note();
        let (url, task) = peer(vec![event.clone()], end).await;
        let out = timeout(Duration::from_secs(5), command(&args(&[url], 1)).output())
            .await
            .unwrap()
            .unwrap();
        task.await.unwrap();
        assert_eq!(out.status.code(), Some(if end == "eose" { 0 } else { 1 }));
        let text = String::from_utf8(out.stdout).unwrap();
        let rows: Vec<Value> = text
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows[0]["event"], event);
        assert_eq!(
            rows[1]["end"],
            if end == "eose" { "eose" } else { "closed" }
        );
        if end == "controls" {
            assert_eq!(rows[1]["error"], CONTROLS);
        }
        assert!(!text.as_bytes().contains(&0x7f), "raw DEL");
        assert!(
            text.chars().all(|c| c == '\n' || !c.is_control()),
            "raw terminal control"
        );
        assert!(text.contains("café 雪 🦀"), "ordinary Unicode preserved");
        assert!(text.contains(r"\\u007f"), "literal escape preserved");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn invalid_utf8_argument_is_usage_without_contact() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let mut cmd = command(&args(&[url], 1));
    cmd.arg(OsString::from_vec(vec![0xff]));
    let out = timeout(
        Duration::from_secs(5),
        cmd.spawn().unwrap().wait_with_output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "kili: arguments must be valid UTF-8\n"
    );
    assert!(
        timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn failed_stderr_preserves_usage_and_output_error_codes() {
    let a = vec!["req".into(), "bad".into()];
    let control = command(&a).output().await.unwrap();
    assert_eq!(control.status.code(), Some(2));
    assert!(!control.stderr.is_empty());
    let mut cmd = command(&a);
    cmd.stderr(
        std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap(),
    );
    let out = timeout(
        Duration::from_secs(5),
        cmd.spawn().unwrap().wait_with_output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());

    let (url, task) = peer(vec![note("output failure", 1)], "eose").await;
    let mut cmd = command(&args(&[url], 1));
    for stream in [true, false] {
        let full = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        if stream {
            cmd.stdout(full);
        } else {
            cmd.stderr(full);
        }
    }
    let out = timeout(
        Duration::from_secs(5),
        cmd.spawn().unwrap().wait_with_output(),
    )
    .await
    .unwrap()
    .unwrap();
    task.await.unwrap();
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn failed_stderr_keeps_clean_and_partial_jsonl() {
    for end in ["eose", "controls"] {
        let event = note("stderr failure", 1);
        let (url, task) = peer(vec![event.clone()], end).await;
        let mut cmd = command(&args(&[url], 1));
        cmd.stderr(
            std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        );
        let out = timeout(
            Duration::from_secs(5),
            cmd.spawn().unwrap().wait_with_output(),
        )
        .await
        .unwrap()
        .unwrap();
        task.await.unwrap();
        assert_eq!(out.status.code(), Some(if end == "eose" { 0 } else { 1 }));
        let text = String::from_utf8(out.stdout).unwrap();
        let rows: Vec<Value> = text
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["event"], event);
        assert_eq!(
            rows[1]["end"],
            if end == "eose" { "eose" } else { "closed" }
        );
        if end == "controls" {
            assert_eq!(rows[1]["error"], CONTROLS);
        }
    }
}

#[cfg(unix)]
#[path = "support/finite.rs"]
mod finite;
