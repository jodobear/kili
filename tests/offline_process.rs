use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};
const AUTHOR: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
fn run(args: &[&str], bytes: &[u8]) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kili"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    child.wait_with_output().unwrap()
}
#[test]
fn public_identifier_roundtrip_and_secret_refusal() {
    let known = run(
        &[
            "id",
            "npub",
            "aa4fc8665f5696e33db7e1a572e3b0f5b3d615837b0f362dcb1c8068b098c7b4",
        ],
        b"",
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&known.stdout).unwrap()["value"],
        "npub14f8usejl26twx0dhuxjh9cas7keav9vr0v8nvtwtrjqx3vycc76qqh9nsy"
    );
    let encoded = run(&["id", "npub", AUTHOR], b"");
    assert!(encoded.status.success());
    let row: Value = serde_json::from_slice(&encoded.stdout).unwrap();
    assert!(row["value"].as_str().unwrap().starts_with("npub1"));
    let decoded = run(&["id", "hex", row["value"].as_str().unwrap()], b"");
    assert!(decoded.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&decoded.stdout).unwrap()["value"],
        AUTHOR
    );
    for args in [
        vec!["id", "hex", "nsec1wrong"],
        vec!["id", "npub", "bad"],
        vec!["id", "note", AUTHOR, "extra"],
    ] {
        let out = run(&args, b"");
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
}
#[test]
fn unsigned_draft_exact_fields_and_input_bounds() {
    let args = [
        "draft",
        "--pubkey",
        AUTHOR,
        "--created-at",
        "60",
        "--kind",
        "0",
    ];
    let out = run(&args, b"hello\n");
    assert!(out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({"pubkey":AUTHOR,"created_at":60,"kind":0,"tags":[],"content":"hello\n"})
    );
    for bytes in [vec![255], vec![b'x'; 65537]] {
        let out = run(&args, &bytes);
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
}

#[tokio::test]
async fn metadata_request_preserves_kind_on_wire_and_local_filter() {
    use futures::{SinkExt, StreamExt};
    use nostr::prelude::*;
    use tokio::{
        net::TcpListener,
        time::{Duration, timeout},
    };
    use tokio_tungstenite::{accept_async, tungstenite::Message};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let keys = Keys::new(SecretKey::from_hex(&format!("{:064x}", 1)).unwrap());
    let event = EventBuilder::new(Kind::Metadata, "{\"name\":\"test\"}")
        .custom_created_at(Timestamp::from_secs(60))
        .finalize(&keys)
        .unwrap();
    let expected = serde_json::to_value(event).unwrap();
    let sent = expected.clone();
    let peer = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(socket).await.unwrap();
        let req: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(
            req[2],
            json!({"authors":[crate::AUTHOR],"kinds":[0],"limit":1})
        );
        ws.send(Message::text(json!(["EVENT", req[1], sent]).to_string()))
            .await
            .unwrap();
        ws.send(Message::text(json!(["EOSE", req[1]]).to_string()))
            .await
            .unwrap();
        while let Some(Ok(message)) = ws.next().await {
            if message.is_close() {
                break;
            }
        }
    });
    let out = timeout(
        Duration::from_secs(4),
        tokio::process::Command::new(env!("CARGO_BIN_EXE_kili"))
            .args([
                "req",
                "--author",
                crate::AUTHOR,
                "--kind",
                "0",
                "--limit",
                "1",
                "--timeout-ms",
                "1000",
                &url,
            ])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(out.status.success(), "{:?}", out);
    let rows: Vec<Value> = out
        .stdout
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    assert_eq!(rows[0]["event"], expected);
    timeout(Duration::from_secs(2), peer)
        .await
        .unwrap()
        .unwrap();
}
