use super::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

async fn help(name: &str) -> String {
    let args: Vec<_> = if name.is_empty() {
        vec!["--help".into()]
    } else {
        vec![name.into(), "--help".into()]
    };
    // Keep stdin open. Help must finish without waiting for input or EOF.
    let mut child = command(&args).stdin(Stdio::piped()).spawn().unwrap();
    let _input = child.stdin.take().unwrap();
    let out = timeout(Duration::from_secs(3), child.wait_with_output())
        .await
        .expect("help must not wait for stdin")
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    String::from_utf8(out.stdout).unwrap()
}

#[tokio::test]
async fn scoped_help_streams_limits_and_refusals() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let main = help("").await;
    assert!(main.contains("--public-read"));
    for name in ["req", "fetch", "count", "profile"] {
        let page = help(name).await;
        assert!(
            page.contains("--public-read") && page.contains("wss://"),
            "{name}"
        );
    }
    assert!(main.starts_with("kili <command> [options]\n"));
    assert!(main.lines().count() < 30, "main is a command index");
    assert_eq!(
        timeout(Duration::from_secs(3), command(&["-h".into()]).output())
            .await
            .unwrap()
            .unwrap()
            .stdout,
        main.as_bytes()
    );
    let mut outputs = vec![main];
    for name in [
        "id", "draft", "req", "verify", "publish", "schedule", "serve",
    ] {
        let text = help(name).await;
        for section in [
            "Usage:\n",
            "Inputs and limits:\n",
            "Examples:\n",
            "Exit status:\n",
        ] {
            assert!(text.contains(section), "{name} missing {section}");
        }
        assert!(text.contains(&format!("kili {name}")));
        match name {
            "id" => {
                for contract in [
                    "128 bytes",
                    "No nsec or secret keys",
                    "Hex input accepts either case",
                    "canonical lowercase npub/note",
                    "\"type\":\"identifier\"",
                    "\"value\"",
                ] {
                    assert!(text.contains(contract), "{contract}");
                }
            }
            "draft" => {
                for contract in [
                    "UTF-8 stdin content: at most 65536 bytes.",
                    "Encoded signed EVENT limit:\n  65536 bytes,",
                    "JSON escaping",
                    "policy file also has a separate 65536-byte limit.",
                    "lowercase public key",
                    "No secret keys",
                ] {
                    assert!(text.contains(contract), "{contract}");
                }
            }
            "req" => {
                for contract in [
                    "1..=1000",
                    "Unlike nak:",
                    "--checkpoint-in",
                    "--checkpoint-out",
                    "current filters",
                    "fresh-run outcome",
                ] {
                    assert!(text.contains(contract), "{contract}");
                }
            }
            "verify" => {
                assert!(text.contains("65536"));
                assert!(text.contains("1: invalid/empty input"));
                assert!(!text.contains("schedule run"));
            }
            "publish" => {
                for contract in [
                    "publish --timeout-ms",
                    "accepted, rejected, unsent, unknown",
                    "Unknown never permits automatic retry",
                    "before contact",
                ] {
                    assert!(text.contains(contract), "{contract}");
                }
                assert!(!text.contains("--author"));
            }
            "serve" => {
                for contract in ["--scenario PATH", "127.0.0.1", "EOF", "one client"] {
                    assert!(text.contains(contract), "{contract}");
                }
            }
            "schedule" => {
                for contract in [
                    "--mode sign-later",
                    "independently authorize",
                    "complete ordered",
                    "never resend",
                    "private stdin/stdout pipes",
                ] {
                    assert!(text.contains(contract), "{contract}");
                }
            }
            _ => unreachable!(),
        }
        assert!(!outputs.contains(&text), "each command has scoped help");
        outputs.push(text);
        // A help flag must not hide malformed or extra arguments.
        let out = timeout(
            Duration::from_secs(3),
            command(&[name.into(), "--help".into(), "unexpected".into()]).output(),
        )
        .await
        .unwrap()
        .unwrap();
        if name != "schedule" {
            assert!(out.stdout.is_empty());
        }
        assert_eq!(out.status.code(), Some(2));
    }
    assert!(
        timeout(Duration::from_millis(30), listener.accept())
            .await
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn help_output_failure_is_not_success() {
    for name in [
        "", "id", "draft", "req", "verify", "publish", "schedule", "serve",
    ] {
        let args = if name.is_empty() {
            vec!["--help".into()]
        } else {
            vec![name.into(), "--help".into()]
        };
        let mut child = command(&args)
            .stdout(
                std::fs::File::options()
                    .write(true)
                    .open("/dev/full")
                    .unwrap(),
            )
            .spawn()
            .unwrap();
        assert_eq!(
            timeout(Duration::from_secs(3), child.wait())
                .await
                .unwrap()
                .unwrap()
                .code(),
            Some(1)
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn documented_examples_run_offline_and_on_owned_loopback() {
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let path = std::env::temp_dir().join(format!("cli-help-examples-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let scratch = Scratch(path);
    fs::create_dir(scratch.0.join("jobs")).unwrap();
    fs::set_permissions(scratch.0.join("jobs"), fs::Permissions::from_mode(0o700)).unwrap();
    let event = note("help example", 10);
    fs::write(scratch.0.join("signed-event.json"), event.to_string()).unwrap();
    fs::write(
        scratch.0.join("signed-events.jsonl"),
        format!("{event}\n{event}\n"),
    )
    .unwrap();
    fs::create_dir_all(scratch.0.join("relay/scenarios")).unwrap();
    fs::write(
        scratch.0.join("relay/scenarios/read.json"),
        include_bytes!("../../relay/scenarios/read.json"),
    )
    .unwrap();
    let mut executed = 0;
    for name in ["verify", "req", "publish", "schedule", "serve"] {
        let text = help(name).await;
        let examples = text
            .split("Examples:\n")
            .nth(1)
            .unwrap()
            .split("\nExit status:")
            .next()
            .unwrap();
        for line in examples
            .lines()
            .filter_map(|line| line.strip_prefix("  kili "))
        {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/", listener.local_addr().unwrap());
            let network = name == "req" || name == "publish" || line.starts_with("schedule run ");
            if line.starts_with("schedule run ") {
                // Independent host fixture supplies current grant and due window.
                // No ID or permission is inferred from job output/state.
                let mut create = command(&[
                    "schedule".into(),
                    "create".into(),
                    "--job".into(),
                    "jobs/ready".into(),
                    "--due".into(),
                    "1".into(),
                    "--expires".into(),
                    "18446744073709551615".into(),
                    url.clone(),
                ]);
                let out = timeout(
                    Duration::from_secs(3),
                    create
                        .current_dir(&scratch.0)
                        .stdin(fs::File::open(scratch.0.join("signed-event.json")).unwrap())
                        .spawn()
                        .unwrap()
                        .wait_with_output(),
                )
                .await
                .unwrap()
                .unwrap();
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            // Execute the literal documented shell suffix. Only the executable path
            // is supplied separately, so quoting, flags, redirects and paths are tested.
            let mut cmd = Command::new("sh");
            cmd.args(["-c", &format!("exec \"$CLI\" {line}")])
                .env("CLI", env!("CARGO_BIN_EXE_kili"))
                .env("AUTHOR", AUTHOR)
                .env("RELAY", &url)
                .env("APPROVED_ID", event["id"].as_str().unwrap())
                .current_dir(&scratch.0)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let mut child = cmd.spawn().unwrap();
            let live = line.contains("--live");
            if !live {
                drop(child.stdin.take());
            }
            let exchange = async {
                if !network {
                    return;
                }
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(stream).await.unwrap();
                let row: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                if name == "req" {
                    assert_eq!(row[0], "REQ");
                    assert_eq!(row[2], json!({"authors":[AUTHOR],"kinds":[1],"limit":20}));
                    // Restore example receives no new note. Cache must supply it.
                    if !line.contains("--checkpoint-in") {
                        ws.send(Message::text(json!(["EVENT", row[1], event]).to_string()))
                            .await
                            .unwrap();
                    }
                    ws.send(Message::text(json!(["EOSE", row[1]]).to_string()))
                        .await
                        .unwrap();
                } else {
                    assert_eq!(row, json!(["EVENT", event]));
                    ws.send(Message::text(
                        json!(["OK", event["id"], true, "saved"]).to_string(),
                    ))
                    .await
                    .unwrap();
                }
                while let Some(frame) = ws.next().await {
                    match frame {
                        Ok(Message::Close(_)) | Err(_) => break,
                        _ => {}
                    }
                }
            };
            let collect = async {
                let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
                let mut rows = Vec::new();
                let mut stopped = false;
                while let Some(line) = lines.next_line().await.unwrap() {
                    let row: Value = serde_json::from_str(&line).unwrap();
                    if live && row["type"] == "relay" && row["end"] == "eose" && !stopped {
                        child
                            .stdin
                            .as_mut()
                            .unwrap()
                            .write_all(b"stop\n")
                            .await
                            .unwrap();
                        drop(child.stdin.take());
                        stopped = true;
                    }
                    rows.push(row);
                }
                assert!(!live || stopped, "live example witnessed fresh EOSE");
                let out = child.wait_with_output().await.unwrap();
                assert_eq!(
                    out.status.code(),
                    Some(0),
                    "{line}: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
                assert!(out.stderr.is_empty());
                if name == "req" {
                    assert!(
                        rows.iter()
                            .any(|r| r["type"] == "event" && r["event"] == event),
                        "{line}: {rows:?}"
                    );
                    assert!(
                        rows.iter()
                            .any(|r| r["type"] == "relay" && r["end"] == "eose")
                    );
                } else if name == "serve" {
                    assert_eq!(rows.len(), 2);
                    assert_eq!(rows[0]["type"], "ready");
                    assert!(
                        rows[0]["url"]
                            .as_str()
                            .unwrap()
                            .starts_with("ws://127.0.0.1:")
                    );
                    assert_eq!(rows[1]["type"], "shutdown");
                    assert_eq!(rows[1]["ok"], true);
                    assert_eq!(rows[1]["connections"], 0);
                } else if name == "verify" {
                    assert_eq!(rows.len(), if line.contains("--jsonl") { 2 } else { 1 });
                    assert!(
                        rows.iter()
                            .all(|r| r["valid"] == true && r["id"] == event["id"])
                    );
                } else if name == "publish" {
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0]["outcome"], "accepted");
                    assert_eq!(rows[0]["id"], event["id"]);
                } else {
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0]["id"], event["id"]);
                    assert!(rows[0]["error"].is_null());
                    let action = line.split_whitespace().nth(1).unwrap();
                    assert_eq!(rows[0]["action"], action);
                    assert_eq!(
                        rows[0]["state"],
                        match action {
                            "cancel" => "cancelled",
                            "run" => "attempted",
                            _ => "scheduled",
                        }
                    );
                    if action == "run" {
                        assert_eq!(rows[0]["outcome"], "accepted");
                    }
                }
            };
            timeout(Duration::from_secs(6), async {
                tokio::join!(exchange, collect);
            })
            .await
            .expect("example and peer must retire");
            assert!(
                timeout(Duration::from_millis(20), listener.accept())
                    .await
                    .is_err(),
                "no extra contact: {line}"
            );
            executed += 1;
        }
    }
    assert_eq!(executed, 11, "all documented command examples selected");
    assert!(scratch.0.join("cache-a").is_file());
    assert!(scratch.0.join("cache-b").is_file());
}

#[cfg(unix)]
#[tokio::test]
async fn documented_id_and_draft_examples_have_exact_json() {
    let cases = [
        (
            "id",
            json!({"type":"identifier", "format":"npub", "value":"npub10xlxvlhemja6c4dqv22uapctqupfhlxm9h8z3k2e72q4k9hcz7vqpkge6d"}),
        ),
        (
            "draft",
            json!({"pubkey":AUTHOR, "created_at":60, "kind":1, "tags":[], "content":"hello"}),
        ),
    ];
    for (name, expected) in cases {
        let text = help(name).await;
        let example = text
            .split("Examples:\n")
            .nth(1)
            .unwrap()
            .split("\nExit status:")
            .next()
            .unwrap()
            .trim();
        assert_eq!(example.lines().count(), 1, "execute every offline example");
        let script = format!("kili() {{ \"$CLI\" \"$@\"; }}; {example}");
        let out = timeout(
            Duration::from_secs(3),
            Command::new("sh")
                .args(["-c", &script])
                .env("CLI", env!("CARGO_BIN_EXE_kili"))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(out.status.code(), Some(0), "{name}: {:?}", out.stderr);
        assert!(out.stderr.is_empty());
        assert_eq!(out.stdout.iter().filter(|&&b| b == b'\n').count(), 1);
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            expected
        );
    }
}
