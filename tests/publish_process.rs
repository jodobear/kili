use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, net::TcpListener, process::Command, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};

fn event() -> Value {
    serde_json::from_str::<Value>(include_str!("../dev/publish.pinned.json")).unwrap()["fixtures"]
        [0]
    .clone()
}
fn command(urls: &[String]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kili"));
    cmd.args(["publish", "--timeout-ms", "300"])
        .args(urls)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}
async fn run(raw: &[u8], urls: &[String]) -> (i32, Vec<Value>) {
    let mut child = command(urls).spawn().unwrap();
    child.stdin.take().unwrap().write_all(raw).await.unwrap();
    let out = timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(!out.stdout.contains(&0x1b));
    assert!(!out.stderr.contains(&0x1b));
    let rows = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    (out.status.code().unwrap(), rows)
}
async fn peer(mode: &'static str) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (socket, _) = timeout(Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut ws = accept_async(socket).await.unwrap();
        let frame = timeout(Duration::from_secs(3), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let wire: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert_eq!(wire, json!(["EVENT", event()]));
        let id = wire[1]["id"].as_str().unwrap();
        // Neither wrong-ID nor malformed OK may decide the result.
        for frame in [
            json!(["OK", "0".repeat(64), true, "wrong"]),
            json!(["OK", id, "true", "malformed"]),
        ] {
            ws.send(Message::text(frame.to_string())).await.unwrap();
        }
        if mode == "disconnect" {
            ws.close(None).await.unwrap();
        } else if mode != "silent" {
            ws.send(Message::text(
                json!([
                    "OK",
                    id,
                    mode == "accept",
                    "reason\n\t\u{1b}\u{7f}\u{85} literal \\n 🌰"
                ])
                .to_string(),
            ))
            .await
            .unwrap();
        }
        timeout(Duration::from_secs(3), async {
            if let Some(frame) = ws.next().await {
                assert!(
                    matches!(frame, Ok(Message::Close(_)) | Err(_)),
                    "unexpected additional publication"
                );
            }
        })
        .await
        .expect("socket teardown");
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "no reconnect"
        );
    });
    (url, task)
}
#[tokio::test]
async fn correlated_ack_and_uncertainty_in_argument_order() {
    let mut urls = vec![];
    let mut tasks = vec![];
    for mode in ["silent", "accept", "reject", "disconnect"] {
        let (url, task) = peer(mode).await;
        urls.push(url);
        tasks.push(task);
    }
    let (code, rows) = run(&serde_json::to_vec(&event()).unwrap(), &urls).await;
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(code, 1);
    assert_eq!(rows.len(), 4);
    for ((row, url), outcome) in rows
        .iter()
        .zip(urls)
        .zip(["unknown", "accepted", "rejected", "unknown"])
    {
        assert_eq!(row["type"], "publish");
        assert_eq!(row["relay"], url);
        assert_eq!(row["id"], event()["id"]);
        assert_eq!(row["outcome"], outcome);
        if outcome == "unknown" {
            assert!(row["message"].is_null());
        }
        if outcome == "accepted" || outcome == "rejected" {
            assert_eq!(
                row["message"],
                "reason\n\t\u{1b}\u{7f}\u{85} literal \\n 🌰"
            );
        }
    }
}
#[tokio::test]
async fn all_accepted_exits_zero() {
    let (url, task) = peer("accept").await;
    let (code, rows) = run(&serde_json::to_vec(&event()).unwrap(), &[url]).await;
    task.await.unwrap();
    assert_eq!(code, 0);
    assert_eq!(rows[0]["outcome"], "accepted");
}
#[tokio::test]
async fn no_contact_before_eof() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let mut child = command(&[url]).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(&serde_json::to_vec(&event()).unwrap())
        .await
        .unwrap();
    assert!(
        timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
    assert!(child.try_wait().unwrap().is_none());
    input.write_all(b" trailing").await.unwrap();
    drop(input);
    let out = timeout(Duration::from_secs(3), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(
        timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn invalid_inputs_and_usage_never_contact() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let raw = serde_json::to_string(&event()).unwrap();
    for extra in [
        vec!["wss://first.example.org/"],
        vec!["--public-read", "wss://first.example.org/"],
    ] {
        let out = timeout(
            Duration::from_secs(3),
            command(std::slice::from_ref(&url))
                .args(extra)
                .stdin(std::fs::File::open("fixtures/network_note.json").unwrap())
                .spawn()
                .unwrap()
                .wait_with_output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
    let mut bad_sig = event();
    bad_sig["sig"] = json!("0".repeat(128));
    let mut bad_id = event();
    bad_id["id"] = json!("0".repeat(64));
    for raw in [
        String::new(),
        "{".into(),
        format!("[{raw}]"),
        format!("{raw}{raw}"),
        format!("{{\"extension\":true,{}", &raw[1..]),
        format!("{{\"\\u0069d\":\"x\",{}", &raw[1..]),
        bad_sig.to_string(),
        bad_id.to_string(),
        format!("{raw}{}", " ".repeat(65536)),
    ] {
        let (code, rows) = run(raw.as_bytes(), std::slice::from_ref(&url)).await;
        assert_eq!(code, 2);
        assert!(rows.is_empty());
    }
    for extra in [
        "--live",
        "--author",
        "--timeout-ms",
        "ws://example.com/",
        "ws://127.0.0.1:1/path",
    ] {
        let out = command(std::slice::from_ref(&url))
            .arg(extra)
            .output()
            .await
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
    let out = Command::new(env!("CARGO_BIN_EXE_kili"))
        .args(["publish", "--help"])
        .output()
        .await
        .unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("publish --timeout-ms")
    );
    assert!(
        timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn handshake_rejection_is_unsent() {
    use tokio::io::AsyncReadExt;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0; 4096];
        let n = socket.read(&mut buf).await.unwrap();
        assert!(n > 0);
        socket
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let n = timeout(Duration::from_secs(3), socket.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 0);
    });
    let (code, rows) = run(&serde_json::to_vec(&event()).unwrap(), &[url]).await;
    task.await.unwrap();
    assert_eq!(code, 1);
    assert_eq!(rows[0]["outcome"], "unsent");
    assert!(rows[0]["message"].is_null());
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_after_receipt_is_unknown_and_closes_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let mut child = command(&[url]).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&event()).unwrap())
        .await
        .unwrap();
    let (socket, _) = timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut ws = accept_async(socket).await.unwrap();
    let frame = timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(frame.to_text().unwrap()).unwrap(),
        json!(["EVENT", event()])
    );
    assert!(
        Command::new("kill")
            .args(["-INT", &child.id().unwrap().to_string()])
            .status()
            .await
            .unwrap()
            .success()
    );
    let out = timeout(Duration::from_secs(3), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let row: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(row["outcome"], "unknown");
    timeout(Duration::from_secs(2), async {
        while let Some(frame) = ws.next().await {
            if matches!(frame, Ok(Message::Close(_)) | Err(_)) {
                break;
            }
        }
    })
    .await
    .unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn broken_output_and_stderr_preserve_cleanup_and_exit() {
    for broken_stdout in [false, true] {
        let (url, task) = peer("accept").await;
        let mut cmd = command(&[url]);
        cmd.stderr(Stdio::from(
            std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        ));
        if broken_stdout {
            cmd.stdout(Stdio::from(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open("/dev/full")
                    .unwrap(),
            ));
        }
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&event()).unwrap())
            .await
            .unwrap();
        let out = timeout(Duration::from_secs(3), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        task.await.unwrap();
        assert_eq!(out.status.code(), Some(if broken_stdout { 1 } else { 0 }));
        if !broken_stdout {
            assert_eq!(
                serde_json::from_slice::<Value>(&out.stdout).unwrap()["outcome"],
                "accepted"
            );
        }
    }
}
