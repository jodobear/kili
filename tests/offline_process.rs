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

#[test]
fn identifier_canonical_encoding_and_existing_case_policy() {
    for (value, hex) in [
        (
            "note1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqn2l0z3",
            "0000000000000000000000000000000000000000000000000000000000000000",
        ),
        (
            "npub10xlxvlhemja6c4dqv22uapctqupfhlxm9h8z3k2e72q4k9hcz7vqpkge6d",
            AUTHOR,
        ),
    ] {
        let out = run(&["id", "hex", value], b"");
        assert!(out.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["value"],
            hex
        );
        for changed in [
            value.to_uppercase(),
            format!("{}{}", value[..5].to_uppercase(), &value[5..]),
        ] {
            let out = run(&["id", "hex", &changed], b"");
            assert_eq!(out.status.code(), Some(2));
            assert!(out.stdout.is_empty());
        }
    }
    for value in [
        "note1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqpwut6lr",
        "note1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqxk0r8n",
        "npub10xlxvlhemja6c4dqv22uapctqupfhlxm9h8z3k2e72q4k9hcz7vq52c4l0",
        "npub10xlxvlhemja6c4dqv22uapctqupfhlxm9h8z3k2e72q4k9hcz7vpuquv8l",
    ] {
        let out = run(&["id", "hex", value], b"");
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn draft_utf8_error_never_discloses_input_and_byte_limit_is_exact() {
    let args = [
        "draft",
        "--pubkey",
        AUTHOR,
        "--created-at",
        "60",
        "--kind",
        "1",
    ];
    let out = run(&args, &vec![b'a'; 65536]);
    assert!(out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["content"]
            .as_str()
            .unwrap()
            .len(),
        65536
    );
    let mut private = vec![b'a'; 65535];
    private.push(255);
    let out = run(&args, &private);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"kili: \"draft content must be UTF-8\"\n");
    let out = run(&args, &vec![b'a'; 65537]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[tokio::test]
async fn modern_and_far_future_metadata_on_finite_and_live_paths() {
    use futures::{SinkExt, StreamExt};
    use nostr::prelude::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
        time::{Duration, timeout},
    };
    use tokio_tungstenite::{accept_async, tungstenite::Message};
    let keys = Keys::new(SecretKey::from_hex(&format!("{:064x}", 1)).unwrap());
    let signed = |created| {
        serde_json::to_value(
            EventBuilder::new(Kind::Metadata, "{\"name\":\"clock\"}")
                .custom_created_at(Timestamp::from_secs(created))
                .finalize(&keys)
                .unwrap(),
        )
        .unwrap()
    };
    let modern = signed(1700000000);
    let future = signed(u64::MAX);
    for live in [false, true] {
        for variant in 0..3 {
            let offered = match variant {
                0 => vec![modern.clone()],
                1 => vec![future.clone()],
                _ => vec![modern.clone(), future.clone()],
            };
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/", listener.local_addr().unwrap());
            let peer = tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(socket).await.unwrap();
                let req: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                assert_eq!(
                    req[2],
                    json!({"authors":[crate::AUTHOR],"kinds":[0],"limit":1})
                );
                for event in offered {
                    ws.send(Message::text(json!(["EVENT", req[1], event]).to_string()))
                        .await
                        .unwrap();
                }
                ws.send(Message::text(json!(["EOSE", req[1]]).to_string()))
                    .await
                    .unwrap();
                while let Some(Ok(row)) = ws.next().await {
                    if row.is_close() {
                        break;
                    }
                }
            });
            let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_kili"));
            cmd.arg("req");
            if live {
                cmd.arg("--live");
            }
            cmd.args([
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
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
            let mut child = cmd.spawn().unwrap();
            let mut raw = String::new();
            let output = timeout(Duration::from_secs(5), async {
                if live {
                    let mut reader = BufReader::new(child.stdout.take().unwrap());
                    loop {
                        let mut line = String::new();
                        assert!(reader.read_line(&mut line).await.unwrap() > 0);
                        let row: Value = serde_json::from_str(&line).unwrap();
                        raw.push_str(&line);
                        if row["type"] == "relay" && row["end"] == "eose" {
                            break;
                        }
                    }
                    child
                        .stdin
                        .as_mut()
                        .unwrap()
                        .write_all(b"stop\n")
                        .await
                        .unwrap();
                    child.stdin.take();
                    reader.read_to_string(&mut raw).await.unwrap();
                } else {
                    child.stdin.take();
                }
                child.wait_with_output().await.unwrap()
            })
            .await
            .unwrap();
            raw.push_str(&String::from_utf8(output.stdout).unwrap());
            timeout(Duration::from_secs(2), peer)
                .await
                .unwrap()
                .unwrap();
            let rows: Vec<Value> = raw
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(
                output.status.code(),
                Some(if variant == 0 { 0 } else { 1 }),
                "live={live} case={variant}: {rows:?}"
            );
            let events: Vec<_> = rows.iter().filter(|r| r["type"] == "event").collect();
            if variant == 1 {
                assert!(events.is_empty());
            } else {
                assert_eq!(events.len(), 1);
                assert_eq!(events[0]["event"], modern);
                assert_eq!(events[0]["sources"], json!([url]));
            }
            let report = rows.iter().rev().find(|r| r["type"] == "relay").unwrap();
            assert_eq!(report["accepted"], if variant == 1 { 0 } else { 1 });
            assert_eq!(report["future_dated"], if variant == 0 { 0 } else { 1 });
        }
    }
}

mod public_pointer_checks {
    use serde_json::Value;
    use std::{process::Stdio, time::Duration};
    use tokio::{process::Command, time::timeout};
    async fn run(args: &[&str]) -> std::process::Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kili"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let _open_stdin = child.stdin.take().unwrap();
        timeout(Duration::from_secs(3), child.wait_with_output())
            .await
            .unwrap()
            .unwrap()
    }
    #[tokio::test]
    async fn preview_exact_offline_filters_and_inert_ordered_hints() {
        use serde_json::json;
        let vectors: Value =
            serde_json::from_str(include_str!("../fixtures/public-pointers.json")).unwrap();
        for row in vectors["good"].as_array().unwrap() {
            let code = row["code"].as_str().unwrap();
            let prefix = row["decoded"]["type"].as_str().unwrap();
            let data = &row["decoded"]["data"];
            let out = run(&["id", "preview", code]).await;
            if prefix == "nprofile" {
                assert_eq!(out.status.code(), Some(2));
                assert!(out.stdout.is_empty());
                continue;
            }
            let mut filter = json!({});
            if prefix == "nevent" {
                filter["ids"] = json!([data["id"]]);
                if let Some(author) = data.get("author") {
                    filter["authors"] = json!([author]);
                }
                if let Some(kind) = data.get("kind") {
                    filter["kinds"] = json!([kind]);
                }
            } else {
                filter = json!({"authors":[data["pubkey"]],"kinds":[data["kind"]],"#d":[data["identifier"]]});
            }
            assert_eq!(
                out.status.code(),
                Some(0),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(out.stderr.is_empty());
            assert_eq!(out.stdout.iter().filter(|b| **b == b'\n').count(), 1);
            assert_eq!(
                serde_json::from_slice::<Value>(&out.stdout).unwrap(),
                json!({"type":"lookup-preview","filter":filter,"relay_hints":data["relays"]})
            );
        }
        for code in vectors["bad"].as_array().unwrap() {
            let out = run(&["id", "preview", code.as_str().unwrap()]).await;
            assert_eq!(out.status.code(), Some(2));
            assert!(out.stdout.is_empty());
            assert!(!String::from_utf8_lossy(&out.stderr).contains(code.as_str().unwrap()));
        }
    }

    #[tokio::test]
    async fn preview_listener_positive_control_and_no_contact() {
        use tokio::{
            net::{TcpListener, TcpStream},
            time::Duration,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        // Observe a real permitted connection first; an inert observer cannot pass.
        let client = TcpStream::connect(address).await.unwrap();
        let (peer, _) = timeout(Duration::from_secs(1), listener.accept())
            .await
            .unwrap()
            .unwrap();
        drop((client, peer));
        let hint = format!("ws://{address}/inert");
        let out = run(&[
            "id",
            "nevent",
            super::AUTHOR,
            "--relay",
            &hint,
            "--relay",
            &hint,
        ])
        .await;
        assert_eq!(out.status.code(), Some(0));
        let encoded: Value = serde_json::from_slice(&out.stdout).unwrap();
        let out = run(&["id", "preview", encoded["value"].as_str().unwrap()]).await;
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            serde_json::json!({"type":"lookup-preview","filter":{"ids":[super::AUTHOR]},"relay_hints":[hint,hint]})
        );
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "hint contacted"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn preview_help_usage_and_broken_output() {
        for args in [
            vec!["id", "preview"],
            vec!["id", "preview", "nsec1private-marker"],
            vec!["id", "preview", "bad", "extra"],
        ] {
            let out = run(&args).await;
            assert_eq!(out.status.code(), Some(2));
            assert!(out.stdout.is_empty());
            assert!(!String::from_utf8_lossy(&out.stderr).contains("nsec1private-marker"));
        }
        for args in [
            vec!["id", "preview"],
            vec!["id", "preview", "private-marker", "extra"],
        ] {
            let out = run(&args).await;
            assert_eq!(out.status.code(), Some(2));
            assert!(out.stdout.is_empty());
            let diagnostic = String::from_utf8(out.stderr).unwrap();
            assert!(diagnostic.contains("expected kili id preview POINTER"));
            assert!(!diagnostic.contains("private-marker"));
        }
        let out = run(&["id", "--help"]).await;
        assert_eq!(out.status.code(), Some(0));
        assert!(
            String::from_utf8(out.stdout)
                .unwrap()
                .contains("id preview POINTER")
        );
        let vectors: Value =
            serde_json::from_str(include_str!("../fixtures/public-pointers.json")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_kili"))
            .args([
                "id",
                "preview",
                vectors["good"][0]["code"].as_str().unwrap(),
            ])
            .stdin(Stdio::piped())
            .stdout(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open("/dev/full")
                    .unwrap(),
            )
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let _held = child.stdin.take();
        let out = timeout(Duration::from_secs(3), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
    }

    #[tokio::test]
    async fn public_pointer_vectors_are_offline_exact_and_roundtrip() {
        let vectors: Value =
            serde_json::from_str(include_str!("../fixtures/public-pointers.json")).unwrap();
        let sorted: Value =
            serde_json::from_str(include_str!("../fixtures/public-pointers-sorted.json")).unwrap();
        for (index, row) in vectors["good"].as_array().unwrap().iter().enumerate() {
            let prefix = row["decoded"]["type"].as_str().unwrap();
            let data = &row["decoded"]["data"];
            let out = run(&["id", "inspect", row["code"].as_str().unwrap()]).await;
            assert_eq!(out.status.code(), Some(0));
            assert!(out.stderr.is_empty());
            let parsed: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(
                parsed,
                serde_json::json!({"type":"identifier","format":prefix,"value":data})
            );
            let identity = data[match prefix {
                "nevent" => "id",
                "nprofile" => "pubkey",
                _ => "identifier",
            }]
            .as_str()
            .unwrap();
            let mut args = vec!["id", prefix, identity];
            if prefix == "naddr" {
                args.extend(["--author", data["pubkey"].as_str().unwrap()]);
            }
            if let Some(author) = data["author"].as_str() {
                args.extend(["--author", author]);
            }
            let kind = data["kind"].as_u64().map(|n| n.to_string());
            if let Some(kind) = &kind {
                args.extend(["--kind", kind]);
            }
            for relay in data["relays"].as_array().unwrap() {
                args.extend(["--relay", relay.as_str().unwrap()]);
            }
            let out = run(&args).await;
            assert_eq!(out.status.code(), Some(0));
            assert!(out.stderr.is_empty());
            let encoded: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(encoded["value"], sorted[index]["sorted"]);
            let out = run(&["id", "inspect", encoded["value"].as_str().unwrap()]).await;
            assert_eq!(out.status.code(), Some(0));
            assert_eq!(
                serde_json::from_slice::<Value>(&out.stdout).unwrap(),
                parsed
            );
        }
        for bad in vectors["bad"].as_array().unwrap() {
            let out = run(&["id", "inspect", bad.as_str().unwrap()]).await;
            assert_eq!(out.status.code(), Some(2));
            assert!(out.stdout.is_empty());
            assert!(out.stderr.len() < 1024);
        }
    }

    #[tokio::test]
    async fn independent_long_pointer_inspection_boundaries() {
        let vectors: Value =
            serde_json::from_str(include_str!("../fixtures/public-pointers-long.json")).unwrap();
        for row in vectors.as_array().unwrap() {
            let code = row["code"].as_str().unwrap();
            let bytes = row["bytes"].as_u64().unwrap();
            assert_eq!(code.len() as u64, bytes);
            let out = run(&["id", "inspect", code]).await;
            if bytes == 1023 {
                assert_eq!(out.status.code(), Some(0));
                assert!(out.stderr.is_empty());
                let value: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(value["format"], "nprofile");
                assert_eq!(
                    value["value"]["pubkey"],
                    "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
                );
                let hint = |n| {
                    format!(
                        "wss://example.test/{}",
                        "a".repeat(n - "wss://example.test/".len())
                    )
                };
                assert_eq!(
                    value["value"]["relays"],
                    serde_json::json!([hint(200), hint(200), hint(190)])
                );
            } else {
                assert!(matches!(bytes, 1024 | 1025));
                assert_eq!(out.status.code(), Some(2));
                assert!(out.stdout.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn public_pointer_hints_reject_hidden_bytes_and_preserve_valid_spelling() {
        let fixture: Value =
            serde_json::from_str(include_str!("../fixtures/public-pointer-hints.json")).unwrap();
        for (group, expected) in [("good", 0), ("bad", 2)] {
            for row in fixture[group].as_array().unwrap() {
                let hint = row["hint"].as_str().unwrap();
                let encoded = run(&[
                    "id",
                    "nprofile",
                    fixture["pubkey"].as_str().unwrap(),
                    "--relay",
                    hint,
                ])
                .await;
                let inspected = run(&["id", "inspect", row["code"].as_str().unwrap()]).await;
                for out in [&encoded, &inspected] {
                    assert_eq!(out.status.code(), Some(expected));
                    if expected == 2 {
                        assert!(out.stdout.is_empty());
                        assert!(out.stderr.len() < 1024);
                    } else {
                        assert!(out.stderr.is_empty());
                    }
                }
                if expected == 0 {
                    let expected = serde_json::json!({"pubkey":fixture["pubkey"],"relays":[hint]});
                    assert_eq!(
                        serde_json::from_slice::<Value>(&inspected.stdout).unwrap()["value"],
                        expected
                    );
                    let encoded: Value = serde_json::from_slice(&encoded.stdout).unwrap();
                    let back = run(&["id", "inspect", encoded["value"].as_str().unwrap()]).await;
                    assert_eq!(back.status.code(), Some(0));
                    assert_eq!(
                        serde_json::from_slice::<Value>(&back.stdout).unwrap()["value"],
                        expected
                    );
                }
            }
        }
    }
}

#[path = "support/conversation/mod.rs"]
mod conversation;
