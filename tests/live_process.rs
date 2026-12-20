use futures::{SinkExt, StreamExt};
use nostr::prelude::*;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, Command},
    time::timeout,
};
use tokio_tungstenite::{accept_async, tungstenite::Message};
const AUTHOR: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
fn note(text: &str, time: u64) -> Value {
    let keys = Keys::new(SecretKey::from_hex(&format!("{:064x}", 1)).unwrap());
    serde_json::to_value(
        EventBuilder::new(Kind::TextNote, text)
            .custom_created_at(Timestamp::from_secs(time))
            .finalize(&keys)
            .unwrap(),
    )
    .unwrap()
}
fn command(urls: &[String]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_applecider-cli"));
    c.args([
        "req",
        "--live",
        "--author",
        AUTHOR,
        "--kind",
        "1",
        "--limit",
        "2",
        "--timeout-ms",
        "200",
    ])
    .args(urls)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    c
}
async fn finish(mut child: Child, stop: &[u8]) -> (i32, Vec<Value>) {
    if !stop.is_empty() {
        child.stdin.as_mut().unwrap().write_all(stop).await.unwrap();
    }
    child.stdin.take();
    let output = timeout(Duration::from_secs(4), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(!String::from_utf8_lossy(&output.stderr).contains("secret long invalid input"));
    let rows = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    (output.status.code().unwrap(), rows)
}
async fn peer(mode: &'static str, events: Vec<Value>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (tcp, _) = timeout(Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut ws = accept_async(tcp).await.unwrap();
        let req: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(req[0], "REQ");
        assert_eq!(req[2], json!({"authors":[AUTHOR], "kinds":[1], "limit":2}));
        let id = req[1].as_str().unwrap();
        if mode == "pending-event" {
            ws.send(Message::text(
                json!(["EVENT", id, note("pending", 1)]).to_string(),
            ))
            .await
            .unwrap();
        } else if mode != "silent" {
            ws.send(Message::text(json!(["EOSE", id]).to_string()))
                .await
                .unwrap();
            for e in events {
                ws.send(Message::text(json!(["EVENT", id, e]).to_string()))
                    .await
                    .unwrap();
            }
            if mode == "closed" {
                ws.send(Message::text(
                    json!(["CLOSED", id, "no\u{1b}[31m"]).to_string(),
                ))
                .await
                .unwrap();
            }
            if mode == "disconnect" {
                ws.close(None).await.unwrap();
            }
        }
        timeout(Duration::from_secs(3), async {
            while let Some(msg) = ws.next().await {
                match msg {
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(Message::Text(t)) => {
                        let v: Value = serde_json::from_str(&t).unwrap();
                        assert_eq!(v[0], "CLOSE", "no retries");
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("socket teardown");
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err(),
            "no reconnect"
        );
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
            let row: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().expect("live JSONL"))
                    .unwrap();
            if row["type"] == "snapshot" && row["events"].as_array().is_some_and(|v| !v.is_empty())
            {
                assert_eq!(row["events"], json!([event]));
                break;
            }
        }
    })
    .await
    .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"stop\n")
        .await
        .unwrap();
    child.stdin.take();
    let mut rows = Vec::new();
    while let Some(line) = timeout(Duration::from_secs(3), lines.next_line())
        .await
        .unwrap()
        .unwrap()
    {
        rows.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    assert_eq!(
        timeout(Duration::from_secs(3), child.wait())
            .await
            .unwrap()
            .unwrap()
            .code(),
        Some(0)
    );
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
            let r: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            if r["relay"] == silent && r["end"] == "timeout" {
                assert_eq!(r["terminal"], true);
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(child.try_wait().unwrap().is_none());
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"stop\n")
        .await
        .unwrap();
    let mut rows = Vec::new();
    while let Some(line) = timeout(Duration::from_secs(3), lines.next_line())
        .await
        .unwrap()
        .unwrap()
    {
        rows.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    assert_eq!(child.wait().await.unwrap().code(), Some(1));
    assert!(
        rows.iter()
            .any(|r| r["relay"] == live && r["clean"] == true && r["terminal"] == true)
    );
    a.await.unwrap();
    b.await.unwrap();
}
#[tokio::test]
async fn eof_dirty_frames_closed_disconnect_and_initial_stop() {
    for mode in ["live", "closed", "disconnect", "silent"] {
        let valid = note("verified", 3);
        let mut forged = valid.clone();
        forged["content"] = json!("forged");
        let mut unmatched = valid.clone();
        unmatched["kind"] = json!(2);
        let (url, p) = peer(mode, vec![valid, forged, unmatched, json!({})]).await;
        let mut child = command(&[url]).spawn().unwrap();
        // Await source evidence before EOF, no wall-clock sleep as readiness.
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(2), async {
            while let Some(line) = lines.next_line().await.unwrap() {
                let r: Value = serde_json::from_str(&line).unwrap();
                if r["type"] == "relay" && (r["undecodable"] == 1 || r["terminal"] == true) {
                    break;
                }
            }
        })
        .await
        .unwrap();
        child.stdin.take();
        let mut final_rows = Vec::new();
        while let Some(line) = timeout(Duration::from_secs(3), lines.next_line())
            .await
            .unwrap()
            .unwrap()
        {
            final_rows.push(serde_json::from_str::<Value>(&line).unwrap());
        }
        assert_eq!(child.wait().await.unwrap().code(), Some(1));
        assert_eq!(final_rows.last().unwrap()["type"], "stopped");
        p.await.unwrap();
    }
}
#[tokio::test]
async fn live_usage_and_bounded_invalid_stdin() {
    let output = command(&["ws://example.com:123/".into()])
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let (url, p) = peer("live", vec![]).await;
    let mut child = command(&[url]).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    timeout(Duration::from_secs(2), async {
        loop {
            let r: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            if r["type"] == "relay" && r["eose"] == true {
                break;
            }
        }
    })
    .await
    .unwrap();
    let (code, _) = finish(child, b"secret long invalid input\n").await;
    assert_eq!(code, 1);
    p.await.unwrap();
}

#[tokio::test]
async fn window_limit_order_and_cross_source_sightings() {
    let old = note("old", 1);
    let a = note("tie-a", 10);
    let b = note("tie-b", 10);
    let mut expected = vec![a.clone(), b.clone()];
    expected.sort_by_key(|e| e["id"].as_str().unwrap().to_owned());
    let (u1, p1) = peer("live", vec![old, b.clone(), a.clone(), a.clone()]).await;
    let (u2, p2) = peer("live", vec![a, b]).await;
    let mut child = command(&[u1.clone(), u2.clone()]).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut accepted = std::collections::BTreeMap::new();
    timeout(Duration::from_secs(2), async {
        while accepted.len() < 2 {
            let r: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            if r["type"] == "snapshot" {
                assert!(r["events"].as_array().unwrap().len() <= 2);
            }
            if r["type"] == "relay" && r["accepted"].as_u64().unwrap_or(0) >= 2 {
                accepted.insert(r["relay"].as_str().unwrap().to_owned(), ());
            }
        }
    })
    .await
    .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"stop\n")
        .await
        .unwrap();
    let mut events = Vec::new();
    let mut sources = vec![u1, u2];
    sources.sort();
    while let Some(line) = timeout(Duration::from_secs(3), lines.next_line())
        .await
        .unwrap()
        .unwrap()
    {
        let r: Value = serde_json::from_str(&line).unwrap();
        if r["type"] == "event" {
            assert_eq!(r["sources"], json!(sources));
            events.push(r["event"].clone());
        }
    }
    assert_eq!(events, expected);
    assert_eq!(child.wait().await.unwrap().code(), Some(0));
    p1.await.unwrap();
    p2.await.unwrap();
}

#[tokio::test]
async fn clean_empty_eof_and_stop_before_eose() {
    for mode in ["live", "pending-event"] {
        let (url, p) = peer(mode, vec![]).await;
        let mut child = command(&[url]).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(2), async {
            loop {
                let r: Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                if r["type"] == "relay" && (r["accepted"] == 1 || r["eose"] == true) {
                    break;
                }
            }
        })
        .await
        .unwrap();
        child.stdin.take();
        while timeout(Duration::from_secs(3), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .is_some()
        {}
        assert_eq!(
            child.wait().await.unwrap().code(),
            Some(if mode == "live" { 0 } else { 1 })
        );
        p.await.unwrap();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn broken_and_blocked_stdout_retire_sockets() {
    for blocked in [false, true] {
        let event = note(&"x".repeat(40000), 2);
        let second = note(&"y".repeat(40000), 3);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let (send, gate) = tokio::sync::oneshot::channel();
        let p = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let r: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            ws.send(Message::text(json!(["EOSE", r[1]]).to_string()))
                .await
                .unwrap();
            gate.await.unwrap();
            ws.send(Message::text(json!(["EVENT", r[1], event]).to_string()))
                .await
                .unwrap();
            ws.send(Message::text(json!(["EVENT", r[1], second]).to_string()))
                .await
                .unwrap();
            timeout(Duration::from_secs(3), async {
                while let Some(frame) = ws.next().await {
                    if matches!(frame, Ok(Message::Close(_)) | Err(_)) {
                        break;
                    }
                }
            })
            .await
            .expect("pipe failure closes socket");
        });
        let mut child = command(&[url]).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(2), async {
            loop {
                let r: Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                if r["type"] == "relay" && r["eose"] == true {
                    break;
                }
            }
        })
        .await
        .unwrap();
        let pipe = lines.into_inner().into_inner();
        let _held = if blocked {
            Some(pipe)
        } else {
            drop(pipe);
            None
        };
        let _stdin = child.stdin.take();
        send.send(()).unwrap();
        let result = timeout(Duration::from_secs(3), child.wait()).await;
        if result.is_err() {
            child.kill().await.unwrap();
            let mut errors = String::new();
            tokio::io::AsyncReadExt::read_to_string(&mut child.stderr.take().unwrap(), &mut errors)
                .await
                .unwrap();
            panic!("blocked={blocked}: {errors}");
        }
        assert_eq!(result.unwrap().unwrap().code(), Some(1));
        p.await.unwrap();
    }
}

#[tokio::test]
async fn duplicate_live_and_unsafe_peers_fail_before_contact() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    for suffix in [
        "--live",
        "ws://127.0.0.1:123/path",
        "ws://localhost:123/",
        "ws://127.0.0.1:123/?secret=value",
    ] {
        let output = command(std::slice::from_ref(&url))
            .arg(suffix)
            .output()
            .await
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(
            !String::from_utf8(output.stderr)
                .unwrap()
                .contains("secret=value")
        );
        assert!(
            timeout(Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn sigint_live_retirement() {
    let (url, p) = peer("live", vec![note("signal", 4)]).await;
    let mut child = command(&[url]).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    timeout(Duration::from_secs(2), async {
        loop {
            let r: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            if r["type"] == "relay" && r["eose"] == true {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(
        Command::new("kill")
            .args(["-INT", &child.id().unwrap().to_string()])
            .status()
            .await
            .unwrap()
            .success()
    );
    let _stdin = child.stdin.take();
    assert_eq!(
        timeout(Duration::from_secs(3), child.wait())
            .await
            .unwrap()
            .unwrap()
            .code(),
        Some(1)
    );
    p.await.unwrap();
}

#[tokio::test]
async fn accepted_duplicate_budget_reports_uncertainty() {
    if let Some(progress) = duplicate_budget_trial(false).await {
        panic!("duplicate-budget progress timeout: {progress:?}");
    }
}

#[tokio::test]
async fn duplicate_budget_reports_withheld_batch_progress() {
    let progress = duplicate_budget_trial(true)
        .await
        .expect("peer must report its withheld second batch");
    assert_eq!(progress.reason, "withheld");
    assert_eq!(progress.accepted, 32);
    assert_eq!(progress.target, 64);
    assert_eq!(progress.sent_events, 32);
    assert!(matches!(progress.last_row, "relay" | "snapshot"));
    assert!(progress.pid > 0);
    assert!(progress.endpoint.starts_with("ws://127.0.0.1:"));
    assert!(progress.peer_aborted && progress.child_reaped);
}

#[derive(Debug)]
struct DuplicateProgress {
    reason: &'static str,
    pid: u32,
    endpoint: String,
    accepted: u64,
    target: u64,
    sent_events: usize,
    last_row: &'static str,
    peer_aborted: bool,
    child_reaped: bool,
}

async fn duplicate_budget_trial(withhold: bool) -> Option<DuplicateProgress> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let sent_events = Arc::new(AtomicUsize::new(0));
    let peer_sent = sent_events.clone();
    let event = note("bounded duplicate", 10);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(1);
    let (withheld, mut withheld_ready) = tokio::sync::oneshot::channel();
    let p = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(tcp).await.unwrap();
        let r: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        ws.send(Message::text(json!(["EOSE", r[1]]).to_string()))
            .await
            .unwrap();
        let wire = json!(["EVENT", r[1], event]).to_string();
        for batch in 0..257 {
            rx.recv().await.unwrap();
            if withhold && batch == 1 {
                // Real peer fault: keep the socket open but send no second batch.
                withheld.send(()).unwrap();
                std::future::pending::<()>().await;
                unreachable!("withheld peer stays open until retirement");
            }
            let n = if batch == 256 { 1 } else { 32 };
            for _ in 0..n {
                ws.send(Message::text(wire.clone())).await.unwrap();
                peer_sent.fetch_add(1, Ordering::Relaxed);
            }
        }
        timeout(Duration::from_secs(3), async {
            while let Some(frame) = ws.next().await {
                if matches!(frame, Ok(Message::Close(_)) | Err(_)) {
                    break;
                }
            }
        })
        .await
        .unwrap();
    });
    let mut child = command(std::slice::from_ref(&url)).spawn().unwrap();
    let pid = child.id().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut target = 32;
    let mut accepted = 0;
    let mut last_row = "none";
    let reason = {
        let observed = timeout(Duration::from_secs(20), async {
            tx.send(()).await.unwrap();
            loop {
                let r: Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                last_row = match r["type"].as_str() {
                    Some("snapshot") => "snapshot",
                    Some("relay") => "relay",
                    Some("event") => "event",
                    Some("stopped") => "stopped",
                    _ => "other",
                };
                if let Some(count) = r["accepted"].as_u64() {
                    accepted = count;
                }
                if r["type"] == "snapshot" {
                    assert!(r["events"].as_array().unwrap().len() <= 1);
                }
                if r["accepted"].as_u64().unwrap_or(0) >= target {
                    if target == 8193 {
                        assert_eq!(r["retention_uncertain"], true);
                        break;
                    }
                    target = (target + 32).min(8193);
                    tx.send(()).await.unwrap();
                }
            }
        });
        tokio::pin!(observed);
        tokio::select! {
            result = &mut observed => if result.is_err() { "deadline" } else { "complete" },
            signal = &mut withheld_ready, if withhold => {
                signal.expect("peer must reach withheld second batch");
                "withheld"
            }
        }
    };
    if reason != "complete" {
        // These samples identify progress, not which component caused a stall.
        let sent_events = sent_events.load(Ordering::Relaxed);
        p.abort();
        let peer_aborted = p.await.is_err_and(|error| error.is_cancelled());
        let child_reaped = matches!(
            timeout(Duration::from_secs(3), child.kill()).await,
            Ok(Ok(()))
        );
        return Some(DuplicateProgress {
            reason,
            pid,
            endpoint: url,
            accepted,
            target,
            sent_events,
            last_row,
            peer_aborted,
            child_reaped,
        });
    }
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"stop\n")
        .await
        .unwrap();
    let mut last = Value::Null;
    while let Some(line) = timeout(Duration::from_secs(3), lines.next_line())
        .await
        .unwrap()
        .unwrap()
    {
        last = serde_json::from_str(&line).unwrap();
    }
    assert_eq!(last["retention_uncertain"], true);
    assert_eq!(last["clean"], false);
    assert_eq!(child.wait().await.unwrap().code(), Some(1));
    p.await.unwrap();
    None
}

#[tokio::test]
async fn each_dirty_evidence_class_prevents_clean_stop() {
    let valid = note("positive control", 5);
    let mut forged = valid.clone();
    forged["content"] = json!("changed");
    let mut unmatched = valid.clone();
    unmatched["kind"] = json!(2);
    for (bad, key) in [
        (forged, "invalid"),
        (unmatched, "unmatched"),
        (json!({}), "undecodable"),
    ] {
        let (url, p) = peer("live", vec![bad, valid.clone()]).await;
        let mut child = command(&[url]).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(2), async {
            loop {
                let r: Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                if r["type"] == "relay" && r[key] == 1 && r["accepted"] == 1 {
                    assert_eq!(r["clean"], false);
                    break;
                }
            }
        })
        .await
        .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"stop\n")
            .await
            .unwrap();
        let mut event_found = false;
        while let Some(line) = timeout(Duration::from_secs(3), lines.next_line())
            .await
            .unwrap()
            .unwrap()
        {
            let r: Value = serde_json::from_str(&line).unwrap();
            if r["type"] == "event" {
                assert_eq!(r["event"], valid);
                event_found = true;
            }
        }
        assert!(event_found);
        assert_eq!(child.wait().await.unwrap().code(), Some(1));
        p.await.unwrap();
    }
}

#[tokio::test]
async fn truncated_stop_prefixes_fail_but_empty_eof_and_full_stop_succeed() {
    for (input, expected) in [
        (b"".as_slice(), 0),
        (b"s", 1),
        (b"st", 1),
        (b"sto", 1),
        (b"stop", 1),
        (b"stop\n", 0),
    ] {
        let (url, p) = peer("live", vec![]).await;
        let mut child = command(&[url]).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(2), async {
            loop {
                let r: Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                if r["eose"] == true {
                    break;
                }
            }
        })
        .await
        .unwrap();
        let (code, _) = finish(child, input).await;
        assert_eq!(code, expected, "input {input:?}");
        p.await.unwrap();
    }
}

#[cfg(target_os = "linux")]
fn full_pipe() -> (std::io::PipeReader, std::io::PipeWriter, usize) {
    let (read, write) = std::io::pipe().unwrap();
    let output=std::process::Command::new("python3").args(["-c","import fcntl,os; n=fcntl.fcntl(0,fcntl.F_GETPIPE_SZ); assert os.write(0,b'x'*n)==n; print(n)"])
        .stdin(write.try_clone().unwrap()).output().unwrap();
    assert!(output.status.success());
    let n = String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    (read, write, n)
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn full_unread_stderr_cannot_block_error_exit() {
    let (_reader, writer, _) = full_pipe();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let mut child = command(&[url])
        .stdout(
            std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        )
        .stderr(writer)
        .spawn()
        .unwrap();
    let _stdin = child.stdin.take();
    assert_eq!(
        timeout(Duration::from_secs(2), child.wait())
            .await
            .expect("failed stdout plus full stderr")
            .unwrap()
            .code(),
        Some(1)
    );
    drop(listener);
    for stdout_failure in [false, true] {
        let (_reader, writer, _) = full_pipe();
        let (url, p) = peer("live", vec![]).await;
        let mut child = command(&[url]).stderr(writer).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(2), async {
            loop {
                let r: Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                if r["eose"] == true {
                    break;
                }
            }
        })
        .await
        .unwrap();
        // Closing stdout forces final-output failure; invalid input tests diagnostics.
        if stdout_failure {
            drop(lines);
            child.stdin.take();
        } else {
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(b"private-control-input\n")
                .await
                .unwrap();
        }
        let _stdin = child.stdin.take();
        assert_eq!(
            timeout(Duration::from_secs(2), child.wait())
                .await
                .expect("bounded stderr exit")
                .unwrap()
                .code(),
            Some(1)
        );
        p.await.unwrap();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn initial_deadline_and_timely_eose_progress_with_full_stdout() {
    use std::io::Read;
    for blocked in [false, true] {
        for timely in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/", listener.local_addr().unwrap());
            let (ready, admitted) = tokio::sync::oneshot::channel();
            let p = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(tcp).await.unwrap();
                let r: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                if timely {
                    ws.send(Message::text(json!(["EOSE", r[1]]).to_string()))
                        .await
                        .unwrap();
                }
                ready.send(()).unwrap();
                if !timely {
                    // Deadline must retire subscription before late EOSE, without stdout drain.
                    let close = timeout(Duration::from_millis(170), async {
                        loop {
                            match ws.next().await {
                                Some(Ok(Message::Text(t)))
                                    if serde_json::from_str::<Value>(&t).unwrap()[0] == "CLOSE" =>
                                {
                                    break;
                                }
                                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                                _ => {}
                            }
                        }
                    })
                    .await;
                    // Still send late frames if socket permits. They must never enter store.
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    let _ = ws
                        .send(Message::text(json!(["EOSE", r[1]]).to_string()))
                        .await;
                    let _ = ws
                        .send(Message::text(
                            json!(["EVENT", r[1], note("late", 100)]).to_string(),
                        ))
                        .await;
                    assert!(close.is_ok(), "deadline waited for stdout");
                }
                timeout(Duration::from_secs(3), async {
                    while let Some(frame) = ws.next().await {
                        if matches!(frame, Ok(Message::Close(_)) | Err(_)) {
                            break;
                        }
                    }
                })
                .await
                .unwrap();
            });
            let (mut read, writer, n) = if blocked {
                full_pipe()
            } else {
                let (r, w) = std::io::pipe().unwrap();
                (r, w, 0)
            };
            let mut cmd = command(&[url]);
            // Existing helper uses 200ms; this case needs 100ms.
            let mut argv: Vec<_> = cmd.as_std().get_args().map(|s| s.to_owned()).collect();
            let index = argv.iter().position(|s| s == "--timeout-ms").unwrap() + 1;
            argv[index] = "100".into();
            cmd = Command::new(env!("CARGO_BIN_EXE_applecider-cli"));
            let mut child = cmd
                .args(argv)
                .stdin(Stdio::piped())
                .stdout(writer)
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            drop(cmd);
            admitted.await.unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            let reader = tokio::task::spawn_blocking(move || {
                let mut padding = vec![0; n];
                read.read_exact(&mut padding).unwrap();
                let mut bytes = Vec::new();
                read.read_to_end(&mut bytes).unwrap();
                bytes
            });
            let sent = child.stdin.as_mut().unwrap().write_all(b"stop\n").await;
            if timely {
                sent.unwrap();
            }
            child.stdin.take();
            assert_eq!(
                timeout(Duration::from_secs(3), child.wait())
                    .await
                    .unwrap()
                    .unwrap()
                    .code(),
                Some(if timely { 0 } else { 1 }),
                "blocked={blocked}, timely={timely}"
            );
            let bytes = reader.await.unwrap();
            let rows: Vec<Value> = String::from_utf8(bytes)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert!(
                !rows.iter().any(|r| r["type"] == "event"),
                "late event admitted"
            );
            assert_eq!(rows.last().unwrap()["clean"], timely);
            p.await.unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn stop_and_sibling_timeout_retire_leases_before_stdout_drain() {
    use std::io::Read;
    let valid = note("before stop", 5);
    let mut urls = Vec::new();
    let mut tasks = Vec::new();
    let mut ready = Vec::new();
    let mut closed = Vec::new();
    for live in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        urls.push(format!("ws://{}/", listener.local_addr().unwrap()));
        let (tx, rx) = tokio::sync::oneshot::channel();
        ready.push(rx);
        let (cx, cr) = tokio::sync::oneshot::channel();
        closed.push(cr);
        let event = valid.clone();
        tasks.push(tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let r: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            if live {
                ws.send(Message::text(json!(["EOSE", r[1]]).to_string()))
                    .await
                    .unwrap();
                ws.send(Message::text(json!(["EVENT", r[1], event]).to_string()))
                    .await
                    .unwrap();
            }
            tx.send(()).unwrap();
            timeout(Duration::from_secs(2), async {
                loop {
                    match ws.next().await {
                        Some(Ok(Message::Text(t)))
                            if serde_json::from_str::<Value>(&t).unwrap()[0] == "CLOSE" =>
                        {
                            break;
                        }
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                        _ => {}
                    }
                }
            })
            .await
            .unwrap();
            cx.send(()).unwrap();
        }));
    }
    let (mut read, writer, n) = full_pipe();
    let mut cmd = command(&urls);
    // 200ms initial deadline. Keep output blocked past that deadline.
    let mut child = cmd.stdout(writer).spawn().unwrap();
    drop(cmd);
    for r in ready {
        r.await.unwrap();
    }
    timeout(Duration::from_millis(350), closed.pop().unwrap())
        .await
        .expect("silent sibling deadline independent of stdout")
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"stop\n")
        .await
        .unwrap();
    child.stdin.take();
    timeout(Duration::from_millis(100), closed.pop().unwrap())
        .await
        .expect("stop independent of stdout")
        .unwrap();
    let reader = tokio::task::spawn_blocking(move || {
        let mut pad = vec![0; n];
        read.read_exact(&mut pad).unwrap();
        let mut b = Vec::new();
        read.read_to_end(&mut b).unwrap();
        b
    });
    assert_eq!(
        timeout(Duration::from_secs(3), child.wait())
            .await
            .unwrap()
            .unwrap()
            .code(),
        Some(1)
    );
    let bytes = reader.await.unwrap();
    let rows: Vec<Value> = String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        rows.iter().any(|r| r["type"] == "event"
            && r["event"] == valid
            && r["sources"] == json!([urls[0]]))
    );
    assert!(
        rows.iter()
            .any(|r| r["relay"] == urls[1] && r["end"] == "timeout")
    );
    assert_eq!(rows.last().unwrap()["type"], "stopped");
    for t in tasks {
        t.await.unwrap();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn noisy_sibling_and_stop_progress_with_blocked_stdout() {
    use std::io::Read;
    let valid = note("before stop", 5);
    let mut urls = Vec::new();
    let mut tasks = Vec::new();
    let mut ready = Vec::new();
    let mut closed = Vec::new();
    for live in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        urls.push(format!("ws://{}/", listener.local_addr().unwrap()));
        let (tx, rx) = tokio::sync::oneshot::channel();
        ready.push(rx);
        let (cx, cr) = tokio::sync::oneshot::channel();
        closed.push(cr);
        let event = valid.clone();
        tasks.push(tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let r: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            if live {
                ws.send(Message::text(json!(["EOSE", r[1]]).to_string()))
                    .await
                    .unwrap();
                ws.send(Message::text(json!(["EVENT", r[1], event]).to_string()))
                    .await
                    .unwrap();
            }
            tx.send(()).unwrap();
            let mut traffic=tokio::time::interval(Duration::from_millis(1));
            timeout(Duration::from_secs(2), async {
                loop {
                    let frame=tokio::select! {
                        frame=ws.next()=>frame,
                        _=traffic.tick(), if live=> {
                            if ws.send(Message::text(json!(["EVENT",r[1],event]).to_string())).await.is_err() {break;}
                            continue;
                        }
                    };
                    match frame {
                        Some(Ok(Message::Text(t)))
                            if serde_json::from_str::<Value>(&t).unwrap()[0] == "CLOSE" =>
                        {
                            break;
                        }
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                        _ => {}
                    }
                }
            })
            .await
            .unwrap();
            cx.send(()).unwrap();
        }));
    }
    let (mut read, writer, n) = full_pipe();
    let mut cmd = command(&urls);
    // 200ms initial deadline. Keep output blocked past that deadline.
    let mut child = cmd.stdout(writer).spawn().unwrap();
    drop(cmd);
    for r in ready {
        r.await.unwrap();
    }
    timeout(Duration::from_millis(350), closed.pop().unwrap())
        .await
        .expect("silent sibling deadline independent of stdout")
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"stop\n")
        .await
        .unwrap();
    child.stdin.take();
    timeout(Duration::from_millis(100), closed.pop().unwrap())
        .await
        .expect("stop independent of stdout")
        .unwrap();
    let reader = tokio::task::spawn_blocking(move || {
        let mut pad = vec![0; n];
        read.read_exact(&mut pad).unwrap();
        let mut b = Vec::new();
        read.read_to_end(&mut b).unwrap();
        b
    });
    assert_eq!(
        timeout(Duration::from_secs(3), child.wait())
            .await
            .unwrap()
            .unwrap()
            .code(),
        Some(1)
    );
    let bytes = reader.await.unwrap();
    let rows: Vec<Value> = String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        rows.iter().any(|r| r["type"] == "event"
            && r["event"] == valid
            && r["sources"] == json!([urls[0]]))
    );
    assert!(
        rows.iter()
            .any(|r| r["relay"] == urls[1] && r["end"] == "timeout")
    );
    assert!(rows.iter().any(|r| r["relay"] == urls[0]
        && r["terminal"] == true
        && r["clean"] == true
        && r["accepted"].as_u64().unwrap_or(0) >= 2));
    assert_eq!(rows.last().unwrap()["type"], "stopped");
    for t in tasks {
        t.await.unwrap();
    }
}
