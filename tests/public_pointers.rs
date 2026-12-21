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
async fn public_pointer_vectors_are_offline_exact_and_roundtrip() {
    let vectors: Value =
        serde_json::from_str(include_str!("../fixtures/public-pointers.json")).unwrap();
    for row in vectors["good"].as_array().unwrap() {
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
