#![cfg(unix)]
use futures::{SinkExt, StreamExt};
use nostr::prelude::*;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
    time::timeout,
};
use tokio_tungstenite::{accept_async, tungstenite::Message};

fn event() -> Value {
    serde_json::from_str::<Value>(include_str!("../dev/publish.pinned.json")).unwrap()["fixtures"]
        [0]
    .clone()
}
fn command(url: &str, author: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kili"));
    c.args([
        "req",
        "--live",
        "--author",
        author,
        "--kind",
        "1",
        "--limit",
        "1",
        "--timeout-ms",
        "1000",
        url,
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    c
}
async fn run(
    listener: &TcpListener,
    options: &[&str],
    emit: bool,
    author: &str,
    occupy: Option<&Path>,
) -> (i32, Vec<Value>, String) {
    let events = if emit { vec![event()] } else { vec![] };
    run_events(listener, options, &events, author, 1, 1, occupy).await
}
async fn run_events(
    listener: &TcpListener,
    options: &[&str],
    events: &[Value],
    author: &str,
    kind: u16,
    limit: usize,
    occupy: Option<&Path>,
) -> (i32, Vec<Value>, String) {
    timeout(Duration::from_secs(8), async {
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kili"));
        cmd.args([
            "req",
            "--live",
            "--author",
            author,
            "--kind",
            &kind.to_string(),
            "--limit",
            &limit.to_string(),
            "--timeout-ms",
            "1000",
            &url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        let mut child = cmd.args(options).spawn().unwrap();
        let peer = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let req: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(req.as_array().unwrap().len(), 3, "exactly one REQ filter");
            assert_eq!(req[0], "REQ");
            assert!(req[1].is_string(), "subscription ID must be a string");
            assert_eq!(
                req[2],
                json!({"authors":[author],"kinds":[kind],"limit":limit})
            );
            for event in events {
                ws.send(Message::text(json!(["EVENT", req[1], event]).to_string()))
                    .await
                    .unwrap();
            }
            ws.send(Message::text(json!(["EOSE", req[1]]).to_string()))
                .await
                .unwrap();
            while let Some(message) = ws.next().await {
                match message {
                    Ok(Message::Close(_)) => {
                        let _ = ws.close(None).await;
                        break;
                    }
                    Ok(Message::Text(text)) => {
                        assert_eq!(serde_json::from_str::<Value>(&text).unwrap()[0], "CLOSE")
                    }
                    Err(_) => break,
                    _ => {}
                }
            }
        };
        let caller = async {
            let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
            let mut rows = Vec::new();
            let mut stopped = false;
            while let Some(line) = lines.next_line().await.unwrap() {
                let row: Value = serde_json::from_str(&line).unwrap();
                if row["type"] == "relay" && row["end"] == "eose" && !stopped {
                    if let Some(path) = occupy {
                        fs::write(path, b"reserved by caller").unwrap();
                    }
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
            assert!(stopped, "no witnessed fresh EOSE");
            let output = child.wait_with_output().await.unwrap();
            (
                output.status.code().unwrap(),
                rows,
                String::from_utf8(output.stderr).unwrap(),
            )
        };
        let (out, ()) = tokio::join!(caller, peer);
        assert!(
            timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err(),
            "no reconnect"
        );
        out
    })
    .await
    .expect("bounded checkpoint process and owned-peer retirement")
}
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "cli-checkpoint-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        Self(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
async fn refused(listener: &TcpListener, flags: &[&str], expected: i32) {
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let mut cmd = command(&url, event()["pubkey"].as_str().unwrap());
    cmd.args(flags);
    cmd.stdin(Stdio::null());
    let out = timeout(Duration::from_secs(3), cmd.output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(expected),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stdout.is_empty());
    assert!(
        timeout(Duration::from_millis(30), listener.accept())
            .await
            .is_err(),
        "invalid input contacted relay"
    );
}

#[tokio::test]
async fn checkpoint_restart_filters_sightings_failures_and_no_grant_resurrection() {
    let scratch = Scratch::new();
    let path = scratch.0.join("first");
    let path = path.to_str().unwrap();
    let old = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let author = event()["pubkey"].as_str().unwrap().to_owned();
    let (code, _, err) = run(&old, &["--checkpoint-out", path], true, &author, None).await;
    assert_eq!(code, 0, "{err}");
    let first_image = fs::read(path).unwrap();
    // Create a trusted image with an inherited revision above one. This exposes
    // incorrect first-snapshot coalescing even when the fresh relay is empty.
    let inherited_peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let inherited_url = format!("ws://{}/", inherited_peer.local_addr().unwrap());
    let mut inherited =
        applecider::store::EventStore::load_checkpoint(Path::new(path), 16 * 1024 * 1024).unwrap();
    let raw: applecider::Event = serde_json::from_value(event()).unwrap();
    inherited.insert(
        applecider::VerifiedEvent::try_from(raw).unwrap(),
        Some(applecider::relay::RelayIdentity::try_new(&inherited_url).unwrap()),
        0,
    );
    assert_eq!(inherited.revision(), 2);
    let enriched = scratch.0.join("enriched");
    inherited
        .save_checkpoint(&enriched, 16 * 1024 * 1024)
        .unwrap();
    let path = enriched.to_str().unwrap();
    let original = fs::read(path).unwrap();
    assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
    let fresh = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let restore_flags = ["--checkpoint-in", path];
    let restarted = run(&fresh, &restore_flags, false, &author, None);
    let (code, rows, err) = tokio::select! {
        _ = old.accept() => panic!("cached sighting resurrected old relay demand"),
        _ = inherited_peer.accept() => panic!("inherited sighting granted demand"),
        result = restarted => result,
    };
    assert_eq!(code, 0, "{err}");
    let cached = rows.iter().find(|r| r["type"] == "event").unwrap();
    assert_eq!(cached["event"], event());
    let mut seen = vec![
        format!("ws://{}/", old.local_addr().unwrap()),
        inherited_url,
    ];
    seen.sort();
    assert_eq!(cached["sources"], json!(seen));
    let first = rows.iter().find(|r| r["type"] == "snapshot").unwrap();
    assert_eq!(first["revision"], 2);
    assert_eq!(first["coalesced"], false);
    assert!(
        rows.iter()
            .filter(|r| r["type"] == "relay")
            .all(|r| r["accepted"] == 0)
    );
    let (code, filtered, err) = run(
        &fresh,
        &["--checkpoint-in", path],
        false,
        &"0".repeat(64),
        None,
    )
    .await;
    assert_eq!(code, 0, "{err}");
    assert!(
        filtered
            .iter()
            .filter(|r| r["type"] == "snapshot")
            .all(|r| r["events"] == json!([]))
    );
    assert!(!filtered.iter().any(|r| r["type"] == "event"));
    refused(&fresh, &["--checkpoint-out", path], 1).await;
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    refused(&fresh, &["--checkpoint-in", path], 1).await;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o755)).unwrap();
    refused(&fresh, &["--checkpoint-in", path], 1).await;
    fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o700)).unwrap();
    let broken = scratch.0.join("bad");
    fs::write(&broken, b"{").unwrap();
    fs::set_permissions(&broken, fs::Permissions::from_mode(0o600)).unwrap();
    refused(&fresh, &["--checkpoint-in", broken.to_str().unwrap()], 1).await;
    let missing = scratch.0.join("missing");
    refused(&fresh, &["--checkpoint-in", missing.to_str().unwrap()], 1).await;
    let link = scratch.0.join("link");
    symlink(path, &link).unwrap();
    refused(&fresh, &["--checkpoint-in", link.to_str().unwrap()], 1).await;
    fs::set_permissions(&broken, fs::Permissions::from_mode(0o644)).unwrap();
    refused(&fresh, &["--checkpoint-in", broken.to_str().unwrap()], 1).await;
    let huge = scratch.0.join("huge");
    let f = fs::File::create(&huge).unwrap();
    f.set_len(16 * 1024 * 1024 + 1).unwrap();
    fs::set_permissions(&huge, fs::Permissions::from_mode(0o600)).unwrap();
    refused(&fresh, &["--checkpoint-in", huge.to_str().unwrap()], 1).await;
    let raced = scratch.0.join("raced");
    let (code, rows, err) = run(
        &fresh,
        &["--checkpoint-out", raced.to_str().unwrap()],
        false,
        &author,
        Some(&raced),
    )
    .await;
    assert_eq!(code, 1);
    assert!(
        err.contains("checkpoint save failed; inspect destination before retry"),
        "{err}"
    );
    assert!(!rows.iter().any(|r| r["type"] == "stopped"));
    assert_eq!(fs::read(&raced).unwrap(), b"reserved by caller");
    for suffix in ["/", "/."] {
        let directory_only = format!("{}{}", scratch.0.join("directory-only").display(), suffix);
        refused(&fresh, &["--checkpoint-out", &directory_only], 1).await;
        assert!(!scratch.0.join("directory-only").exists());
    }
    let pending = scratch.0.join("pending");
    fs::write(pending.with_extension("tmp"), b"abandoned staging").unwrap();
    refused(&fresh, &["--checkpoint-out", pending.to_str().unwrap()], 1).await;
    assert_eq!(fs::read(path).unwrap(), original);
    // A restored file is not enough to construct an execution grant.
    let no_grant = timeout(
        Duration::from_secs(3),
        Command::new(env!("CARGO_BIN_EXE_kili"))
            .args(["req", "--live", "--checkpoint-in", path])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(no_grant.status.code(), Some(2));
    for verb in ["req", "publish"] {
        let out = Command::new(env!("CARGO_BIN_EXE_kili"))
            .args([verb, "--checkpoint-in", path])
            .output()
            .await
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
    }
    assert!(
        timeout(Duration::from_millis(30), old.accept())
            .await
            .is_err()
    );
    assert_eq!(fs::read(scratch.0.join("first")).unwrap(), first_image);
    assert!(
        timeout(Duration::from_millis(30), inherited_peer.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn checkpoint_kind0_versions_restart_with_distinct_sightings() {
    let scratch = Scratch::new();
    let first = scratch.0.join("first");
    let second = scratch.0.join("second");
    let keys = Keys::new(SecretKey::from_hex(&format!("{:064x}", 1)).unwrap());
    let versions: Vec<Value> = [1_700_000_000, 1_700_000_001]
        .into_iter()
        .map(|created| {
            serde_json::to_value(
                EventBuilder::new(
                    Kind::Metadata,
                    format!("{{\"name\":\"version-{created}\"}}"),
                )
                .custom_created_at(Timestamp::from_secs(created))
                .finalize(&keys)
                .unwrap(),
            )
            .unwrap()
        })
        .collect();
    let author = versions[0]["pubkey"].as_str().unwrap();
    let old_a = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let old_b = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fresh = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (code, _, err) = run_events(
        &old_a,
        &["--checkpoint-out", first.to_str().unwrap()],
        &versions[..1],
        author,
        0,
        2,
        None,
    )
    .await;
    assert_eq!(code, 0, "{err}");
    let append_flags = [
        "--checkpoint-in",
        first.to_str().unwrap(),
        "--checkpoint-out",
        second.to_str().unwrap(),
    ];
    let (code, _, err) = tokio::select! {
        contact = old_a.accept() => panic!("restored source granted demand: {contact:?}"),
        result = run_events(&old_b, &append_flags, &versions[1..], author, 0, 2, None) => result,
    };
    assert_eq!(code, 0, "{err}");
    let restore_flags = ["--checkpoint-in", second.to_str().unwrap()];
    let (code, rows, err) = tokio::select! {
        contact = old_a.accept() => panic!("old source A contacted: {contact:?}"),
        contact = old_b.accept() => panic!("old source B contacted: {contact:?}"),
        result = run_events(&fresh, &restore_flags, &[], author, 0, 2, None) => result,
    };
    assert_eq!(code, 0, "{err}");
    let expected = json!([versions[1], versions[0]]);
    let snapshots: Vec<_> = rows.iter().filter(|r| r["type"] == "snapshot").collect();
    assert!(!snapshots.is_empty());
    for snapshot in snapshots {
        assert_eq!(snapshot["events"], expected);
    }
    let retained: Vec<_> = rows.iter().filter(|r| r["type"] == "event").collect();
    assert_eq!(retained.len(), 2);
    for (row, (event, peer)) in retained
        .iter()
        .zip([(&versions[1], &old_b), (&versions[0], &old_a)])
    {
        assert_eq!(row["event"], *event);
        assert_eq!(
            row["sources"],
            json!([format!("ws://{}/", peer.local_addr().unwrap())])
        );
    }
    let evidence: Vec<_> = rows.iter().filter(|r| r["type"] == "relay").collect();
    assert!(!evidence.is_empty());
    let fresh_url = format!("ws://{}/", fresh.local_addr().unwrap());
    assert!(
        evidence
            .iter()
            .all(|r| r["relay"] == fresh_url && r["accepted"] == 0)
    );
    assert!(
        evidence
            .iter()
            .any(|r| r["terminal"] == false && r["end"] == "eose" && r["eose"] == true)
    );
    let terminal: Vec<_> = evidence.iter().filter(|r| r["terminal"] == true).collect();
    assert_eq!(terminal.len(), 1);
    assert_eq!(terminal[0]["end"], "stopped");
    assert_eq!(terminal[0]["eose"], true);
    assert_eq!(terminal[0]["clean"], true);
    let stopped: Vec<_> = rows.iter().filter(|r| r["type"] == "stopped").collect();
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0]["clean"], true);
    for peer in [&old_a, &old_b] {
        assert!(
            timeout(Duration::from_millis(30), peer.accept())
                .await
                .is_err(),
            "old source gained a connection"
        );
    }
}
