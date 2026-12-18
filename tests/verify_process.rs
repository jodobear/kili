// Public signed literals; no signing or product verification oracle.
const NOTE_60: &str = r#"{"id":"e70d4db4b3711c26dbed7b7c10dd2710c490b02a8cd4c82f88d4508f117fbd08","pubkey":"385c3a6ec0b9d57a4330dbd6284989be5bd00e41c535f9ca39b6ae7c521b81cd","created_at":60,"kind":1,"tags":[],"content":"not a profile","sig":"ce7ce8f2eeec8e95a682144bffef3389627977548e73f8eebe603b21e0b3d2224ac86f6b5c73c9d3ab8fa00deb26d7c100f27287307033460659dc1188e4fecc"}"#;
const STRAY_D_44: &str = r#"{"id":"9b1c59c1bc0b7dfc94ddb524819d4e01f62ff824ee7c323a99899bff453c1673","pubkey":"385c3a6ec0b9d57a4330dbd6284989be5bd00e41c535f9ca39b6ae7c521b81cd","created_at":44,"kind":0,"tags":[["d","stray"]],"content":"{\"name\":\"alice-d\"}","sig":"4fccc05ebba91c78e0dc46133b6d73885837e0f6e43e52ac0e5f48e85cc1fb68412289dba4261cfdcec67af1abe9176ab2ae931e8728e7dc3243a7975492cac1"}"#;
fn boundary() -> String {
    // Pinned signed literal: 65,527-byte raw object, 65,537-byte EVENT frame.
    r#"{"id":"7a63fe0469166cba5baaae921d877e9968efd2fc041a580e217c0db22fe0a747","pubkey":"f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9","created_at":60,"kind":1,"tags":[],"content":"BOUNDARY_CONTENT_PLACEHOLDER","sig":"66e9cfebc6626fb6b5e4dd386560e1f066ae664b52328201a55cb53fd83df14ddc71a150405a89f040f86b10cc010f8cf5a223811f80be604b2e9448e8907adb"}"#.replace("BOUNDARY_CONTENT_PLACEHOLDER", &"x".repeat(65193))
}

use serde_json::{Value, json};
use std::{
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

fn command(args: &[&str]) -> Command {
    // Always Cargo-selected. Scratch harness supplies this compile-time value only.
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_applecider-cli"));
    cmd.args(args)
        .env_remove("RUST_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

async fn deliver<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    bytes: &[u8],
) -> std::io::Result<()> {
    writer.write_all(bytes).await?;
    writer.flush().await
}
fn require_delivery(result: std::io::Result<()>) {
    result.expect("complete stdin write and flush required for scored case");
}
fn exact_count(rows: &[Value], expected: usize) {
    assert_eq!(rows.len(), expected, "exact record count");
}

async fn run(args: &[&str], input: &[u8]) -> Output {
    timeout(Duration::from_secs(5), async {
        let mut child = command(args).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let bytes = input.to_vec();
        let writer = tokio::spawn(async move { deliver(&mut stdin, &bytes).await });
        let out = child.wait_with_output().await.unwrap();
        require_delivery(writer.await.unwrap());
        out
    })
    .await
    .expect("CLI exceeded 5s deadline")
}

fn rows(out: &Output, status: i32) -> Vec<Value> {
    assert_eq!(
        out.status.code(),
        Some(status),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.ends_with(b"\n"),
        "output must contain complete JSONL records"
    );
    String::from_utf8(out.stdout.clone())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSONL output"))
        .collect()
}
fn check(row: &Value, index: usize, id: Option<&str>, code: Option<&str>) {
    let mut keys: Vec<_> = row
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["error", "id", "index", "type", "valid"]);
    assert_eq!(row["type"], "verify");
    assert_eq!(row["index"], index);
    assert_eq!(row["valid"], id.is_some());
    assert_eq!(row["id"], id.map_or(Value::Null, |s| json!(s)));
    if id.is_some() {
        assert!(row["error"].is_null());
    } else {
        assert!(!row["error"].as_str().expect("error code").is_empty());
        if let Some(code) = code {
            assert_eq!(row["error"], code);
        }
    }
}
fn id(event: &str) -> String {
    serde_json::from_str::<Value>(event).unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}

#[tokio::test]
async fn raw_pretty_event_and_duplicate_records_verify() {
    let pretty =
        serde_json::to_string_pretty(&serde_json::from_str::<Value>(NOTE_60).unwrap()).unwrap();
    let out = run(&["verify"], pretty.as_bytes()).await;
    let r = rows(&out, 0);
    exact_count(&r, 1);
    check(&r[0], 1, Some(&id(NOTE_60)), None);
    let out = run(
        &["verify", "--jsonl"],
        format!("{NOTE_60}\n{NOTE_60}").as_bytes(),
    )
    .await;
    let r = rows(&out, 0);
    exact_count(&r, 2);
    for (i, row) in r.iter().enumerate() {
        check(row, i + 1, Some(&id(NOTE_60)), None);
    }
}

#[tokio::test]
async fn jsonl_flushes_before_next_input_and_recovers() {
    let expected_id = id(NOTE_60);
    timeout(Duration::from_secs(5), async {
        let mut child = command(&["verify", "--jsonl"]).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        for (i, line) in [NOTE_60, "{", NOTE_60].iter().enumerate() {
            require_delivery(deliver(&mut input, format!("{line}\n").as_bytes()).await);
            let row: Value = serde_json::from_str(
                &output
                    .next_line()
                    .await
                    .unwrap()
                    .expect("record before EOF"),
            )
            .unwrap();
            check(
                &row,
                i + 1,
                if i == 1 { None } else { Some(&expected_id) },
                None,
            );
        }
        drop(input);
        assert!(output.next_line().await.unwrap().is_none());
        assert_eq!(child.wait().await.unwrap().code(), Some(1));
    })
    .await
    .expect("record not flushed before next input");
}

#[tokio::test]
async fn signed_field_edits_and_wrong_signature_fail() {
    let original: Value = serde_json::from_str(NOTE_60).unwrap();
    let changes = [
        ("content", json!("UNTRUSTED_\u{1b}[31m_secret")),
        ("created_at", json!(61)),
        ("kind", json!(2)),
        (
            "pubkey",
            json!("f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9"),
        ),
        ("tags", json!([["t", "changed"]])),
        ("sig", json!("00".repeat(64))),
    ];
    for (field, value) in changes {
        let mut event = original.clone();
        event[field] = value;
        let out = run(
            &["verify"],
            serde_json::to_string(&event).unwrap().as_bytes(),
        )
        .await;
        let r = rows(&out, 1);
        exact_count(&r, 1);
        check(
            &r[0],
            1,
            None,
            Some(if field == "sig" {
                "invalid-signature"
            } else {
                "id-mismatch"
            }),
        );
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains("UNTRUSTED_"));
            assert!(!bytes.contains(&27));
        }
    }
    // Inner tag order is signed, while object field order is not.
    let changed = STRAY_D_44.replace(r#"["d","stray"]"#, r#"["stray","d"]"#);
    assert_ne!(changed, STRAY_D_44);
    let r = rows(&run(&["verify"], changed.as_bytes()).await, 1);
    exact_count(&r, 1);
    check(&r[0], 1, None, Some("id-mismatch"));
    let r = rows(&run(&["verify"], STRAY_D_44.as_bytes()).await, 0);
    exact_count(&r, 1);
    check(&r[0], 1, Some(&id(STRAY_D_44)), None);
}

#[tokio::test]
async fn strict_fields_malformed_lines_recover_without_echo() {
    let mut records = vec![
        "".into(),
        " ".into(),
        "{".into(),
        "null".into(),
        format!("[\"EVENT\",{NOTE_60}]"),
        format!("{NOTE_60}{NOTE_60}"),
        NOTE_60.replacen("{", "{\"unknown_UNTRUSTED_marker\":1,", 1),
        NOTE_60.replacen("{", "{\"content\":\"UNTRUSTED_marker\",", 1),
        NOTE_60.replacen("{", "{\"\\u0063ontent\":\"UNTRUSTED_marker\",", 1),
    ];
    for field in [
        "id",
        "pubkey",
        "created_at",
        "kind",
        "tags",
        "content",
        "sig",
    ] {
        let mut v: Value = serde_json::from_str(NOTE_60).unwrap();
        records.push(NOTE_60.replacen("{", &format!("{{{field:?}:{},", v[field]), 1));
        v.as_object_mut().unwrap().remove(field);
        records.push(v.to_string());
    }
    let n = records.len() + 1;
    let mut input = records.join("\n").into_bytes();
    input.extend_from_slice(b"\n\xff\xfe\n");
    input.extend_from_slice(NOTE_60.as_bytes());
    let out = run(&["verify", "--jsonl"], &input).await;
    let r = rows(&out, 1);
    exact_count(&r, n + 1);
    for (i, row) in r[..n].iter().enumerate() {
        check(row, i + 1, None, None);
    }
    check(&r[n], n + 1, Some(&id(NOTE_60)), None);
    for bytes in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("UNTRUSTED_marker"));
    }
}

#[tokio::test]
async fn byte_limit_includes_whitespace_excludes_lf_not_cr() {
    let boundary = boundary();
    assert_eq!(boundary.len(), 65527);
    let exact = format!("{boundary}{}", " ".repeat(9));
    for input in [boundary.as_str(), exact.as_str()] {
        let r = rows(&run(&["verify"], input.as_bytes()).await, 0);
        exact_count(&r, 1);
        check(&r[0], 1, Some(&id(&boundary)), None);
    }
    let r = rows(&run(&["verify"], format!("{exact} ").as_bytes()).await, 1);
    exact_count(&r, 1);
    check(&r[0], 1, None, Some("too-large"));
    let stream = format!(
        "{exact}\n{exact}\r\n{}\n{NOTE_60}\r\n{NOTE_60}",
        "x".repeat(200_000)
    );
    let r = rows(&run(&["verify", "--jsonl"], stream.as_bytes()).await, 1);
    exact_count(&r, 5);
    check(&r[0], 1, Some(&id(&boundary)), None);
    for (i, row) in r.iter().enumerate().take(3).skip(1) {
        check(row, i + 1, None, Some("too-large"));
    }
    for (i, row) in r.iter().enumerate().take(5).skip(3) {
        check(row, i + 1, Some(&id(NOTE_60)), None);
    }
}

#[tokio::test]
async fn empty_input_fails_and_unknown_options_are_usage() {
    for args in [vec!["verify"], vec!["verify", "--jsonl"]] {
        assert_eq!(run(&args, b"").await.status.code(), Some(1));
    }
    assert_eq!(
        run(&["verify", "--unknown"], b"").await.status.code(),
        Some(2)
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn output_failure_exits_one() {
    timeout(Duration::from_secs(5), async {
        let mut cmd = command(&["verify", "--jsonl"]);
        cmd.stdout(
            std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        );
        let mut child = cmd.spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        require_delivery(deliver(&mut input, format!("{NOTE_60}\n").as_bytes()).await);
        drop(input);
        assert_eq!(child.wait().await.unwrap().code(), Some(1));
    })
    .await
    .expect("output failure deadline");
}
