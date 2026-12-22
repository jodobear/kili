use super::{AUTHOR, run};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

// Signed with nostr-tools, fixed independently of the draft and ancestry APIs.
struct Inputs {
    events: Value,
    dir: PathBuf,
}

impl Inputs {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("kili-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let events: Value = serde_json::from_str(include_str!("events.json")).unwrap();
        for (key, event) in events.as_object().unwrap() {
            fs::write(dir.join(key), event.to_string()).unwrap();
        }
        Self { dir, events }
    }
    fn path(&self, key: &str) -> String {
        self.dir.join(key).into_os_string().into_string().unwrap()
    }
    fn inspect(&self, events: &[&Value], limit: &str, success: bool) -> Value {
        let file = self.path("rows");
        let lines = events
            .iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&file, lines).unwrap();
        check(
            &[
                "thread",
                "inspect",
                "--root",
                &self.path("root"),
                "--events",
                &file,
                "--limit",
                limit,
            ],
            b"",
            success,
        )
    }
}

impl Drop for Inputs {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

fn check(args: &[&str], input: &[u8], success: bool) -> Value {
    let result = run(args, input);
    if success {
        assert!(result.status.success(), "{result:?}");
        assert!(result.stderr.is_empty());
        serde_json::from_slice(&result.stdout).unwrap()
    } else {
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
        assert!(!result.stderr.is_empty() && result.stderr.len() <= 2048);
        Value::Null
    }
}

#[test]
fn reply_keeps_exact_parent_mentions_and_signed_size_limit() {
    let files = Inputs::new("reply");
    let events = &files.events;
    let root = &events["root"];
    let parent = &events["direct"];
    let root_file = files.path("root");
    let parent_file = files.path("direct");
    let args = [
        "draft",
        "reply",
        "--pubkey",
        AUTHOR,
        "--created-at",
        "120",
        "--root",
        &root_file,
        "--parent",
        &parent_file,
        "--mention",
        AUTHOR,
        "--mention",
        events["nested"]["pubkey"].as_str().unwrap(),
    ];
    let expected = json!({"kind":1,"created_at":120,"pubkey":AUTHOR,"content":"café","tags":[
        ["e",root["id"],"","root",AUTHOR],["e",parent["id"],"","reply",parent["pubkey"]],
        ["p",AUTHOR],["p",parent["pubkey"]],["p",events["nested"]["pubkey"]]]});
    assert_eq!(check(&args, "café".as_bytes(), true), expected);
    let mut signed = expected;
    signed["id"] = json!("0".repeat(64));
    signed["sig"] = json!("0".repeat(128));
    signed["content"] = json!("");
    let available = 65536 - json!(["EVENT", signed]).to_string().len();
    let mut text = "é".repeat(available / 2);
    if text.len() < available {
        text.push('x');
    }
    assert_eq!(check(&args, text.as_bytes(), true)["content"], text);
    text.push('x');
    check(&args, text.as_bytes(), false);
    check(&args, &vec![b'"'; 40000], false);
    let mut bad = args;
    let unrelated = files.path("unrelated");
    bad[9] = &unrelated;
    check(&bad, b"", false);
}

#[test]
fn reactions_and_reposts_preserve_version_kind_and_protection() {
    let files = Inputs::new("actions");
    let e = &files.events["article"];
    let coordinate = format!("30023:{}:demo", e["pubkey"].as_str().unwrap());
    let article = files.path("article");
    let mut args = vec![
        "draft",
        "reaction",
        "--pubkey",
        AUTHOR,
        "--created-at",
        "140",
        "--event",
        &article,
    ];
    assert_eq!(
        check(&args, b"+", true),
        json!({"kind":7,"pubkey":AUTHOR,"created_at":140,"content":"+",
        "tags":[["e",e["id"]],["p",e["pubkey"]],["a",coordinate],["k","30023"]]})
    );
    args[1] = "repost";
    args.extend(["--relay", "wss://relay.example/"]);
    check(&args, b"", false);
    args.push("--generic");
    let row = check(&args, b"", true);
    assert_eq!(row["kind"], 16);
    assert_eq!(
        serde_json::from_str::<Value>(row["content"].as_str().unwrap()).unwrap(),
        *e
    );
    assert_eq!(
        row["tags"],
        json!([
            ["e", e["id"], "wss://relay.example/"],
            ["p", e["pubkey"]],
            ["a", coordinate],
            ["k", "30023"]
        ])
    );
    let protected = files.path("protectedNote");
    args[7] = &protected;
    check(&args, b"", false);
    args.pop();
    let row = check(&args, b"", true);
    assert_eq!(row["kind"], 6);
    assert_eq!(row["content"], "");
    args[9] = "wss://relay.example/#hint";
    check(&args, b"", false);
}

#[test]
fn thread_reports_each_missing_parent_once_only_on_request() {
    let files = Inputs::new("missing-parents");
    let e = &files.events;
    let rows = [&e["descendant"], &e["nested"], &e["nested"], &e["mention"]];
    let mut expected = files.inspect(&rows, "1", true);
    assert_eq!(
        expected,
        json!({
            "type":"thread","root":e["root"]["id"],"events":[e["root"]],
            "unresolved":[e["descendant"]["id"],e["nested"]["id"]],
            "invalid":[],"excluded":1,"omitted":0,"coverage":"unknown"
        })
    );
    let root = files.path("root");
    let file = files.path("rows");
    let mut args = vec![
        "thread",
        "inspect",
        "--root",
        &root,
        "--missing-parents",
        "--events",
        &file,
        "--limit",
        "1",
    ];
    expected["missing_parents"] = json!([e["direct"]["id"]]);
    assert_eq!(check(&args, b"", true), expected);

    let mut restored = rows.to_vec();
    restored.push(&e["direct"]);
    let mut resolved = files.inspect(&restored, "1", true);
    assert_eq!(resolved["omitted"], 3);
    assert_eq!(resolved["unresolved"], json!([]));
    resolved["missing_parents"] = json!([]);
    assert_eq!(check(&args, b"", true), resolved);

    let mut forged = e["direct"].clone();
    forged["sig"] = json!("0".repeat(128));
    files.inspect(&[&e["direct"], &forged], "1", false);
    check(&args, b"", false);
    files.inspect(&rows, "1", true);
    args.push("--missing-parents");
    check(&args, b"", false);
}

#[test]
fn thread_resolves_in_reverse_order_and_verifies_duplicates_before_output() {
    for args in [&["thread"][..], &["thread", "bogus"]] {
        let output = run(args, b"");
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("thread --help")
        );
    }
    let files = Inputs::new("thread");
    let e = &files.events;
    let events = [
        &e["nested"],
        &e["duplicate"],
        &e["unrelated"],
        &e["simple"],
        &e["conflict"],
        &e["direct"],
        &e["direct"],
    ];
    assert_eq!(
        files.inspect(&events, "3", true),
        json!({"type":"thread","root":e["root"]["id"],
        "events":[e["root"],e["direct"],e["nested"]],"invalid":[e["duplicate"]["id"],e["conflict"]["id"]],
        "unresolved":[],"excluded":1,"coverage":"unknown","omitted":1})
    );
    let missing = files.inspect(&events[..5], "50", true);
    assert_eq!(missing["events"], json!([e["root"], e["simple"]]));
    assert_eq!(missing["unresolved"], json!([e["nested"]["id"]]));
    let mut forged = e["direct"].clone();
    forged["sig"] = json!("0".repeat(128));
    files.inspect(&[&e["direct"], &forged], "1", false);
    files.inspect(&vec![&e["direct"]; 1001], "1", false);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn conversation_help_examples_and_refusals_with_stdin_held_open() {
    use std::{process::Stdio, time::Duration};
    use tokio::{process::Command, time::timeout};
    async fn held(command: &mut Command, stdout: Stdio, code: i32) -> Vec<u8> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(stdout)
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let _writer = child.stdin.take().unwrap();
        let result = timeout(Duration::from_secs(3), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.status.code(), Some(code), "{result:?}");
        if code == 0 {
            assert!(result.stderr.is_empty());
        } else {
            assert!(result.stdout.is_empty());
        }
        result.stdout
    }
    let files = Inputs::new("conversation-help");
    let root = &files.events["root"];
    let direct = &files.events["direct"];
    fs::write(files.dir.join("root.json"), root.to_string()).unwrap();
    fs::write(files.dir.join("notes.jsonl"), direct.to_string()).unwrap();
    let cli = env!("CARGO_BIN_EXE_kili");
    for form in [
        "draft reply",
        "draft reaction",
        "draft repost",
        "thread",
        "thread inspect",
    ] {
        let mut cmd = Command::new(cli);
        cmd.args(form.split_whitespace()).arg("--help");
        let text = String::from_utf8(held(&mut cmd, Stdio::piped(), 0).await).unwrap();
        assert!(text.contains(&format!("kili {form}")));
        let example = text
            .split_once("Examples:\n")
            .unwrap()
            .1
            .split_once("\nExit status:")
            .unwrap()
            .0
            .trim();
        assert_eq!(example.lines().count(), 1);
        let mut shell = Command::new("sh");
        shell
            .args(["-c", &format!("kili() {{ \"$CLI\" \"$@\"; }}; {example}")])
            .env("CLI", cli)
            .current_dir(&files.dir);
        let value: Value =
            serde_json::from_slice(&held(&mut shell, Stdio::piped(), 0).await).unwrap();
        let expected = if form.starts_with("thread") {
            for field in value.as_object().unwrap().keys() {
                assert!(
                    text.contains(&format!(r#""{field}""#)),
                    "undocumented thread field {field}"
                );
            }
            json!({"type":"thread","root":root["id"],"events":[root,direct],"invalid":[],"unresolved":[],"excluded":0,"omitted":0,"coverage":"unknown"})
        } else {
            json!({"kind":1,"created_at":120,"pubkey":AUTHOR,"content":"Thanks","tags":[["e",root["id"],"","root",AUTHOR],["e",root["id"],"","reply",AUTHOR],["p",AUTHOR]]})
        };
        assert_eq!(value, expected);
        held(
            &mut cmd,
            fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap()
                .into(),
            1,
        )
        .await;
        held(cmd.arg("extra"), Stdio::piped(), 2).await;
    }
}

#[cfg(target_os = "linux")]
#[test]
fn signed_frame_and_escaped_schedule_input_have_independent_limits() {
    use std::os::unix::fs::PermissionsExt;
    let files = Inputs::new("handoff");
    fs::set_permissions(&files.dir, fs::Permissions::from_mode(0o700)).unwrap();
    let path = files.path("root");
    let job = files.path("job");
    let draft = [
        "draft",
        "reply",
        "--pubkey",
        AUTHOR,
        "--created-at",
        "120",
        "--root",
        &path,
        "--parent",
        &path,
    ];
    let create = [
        "schedule",
        "create",
        "--mode",
        "sign-later",
        "--job",
        &job,
        "--due",
        "0",
        "--expires",
        "18446744073709551615",
        "ws://127.0.0.1:9999/",
    ];
    let large = run(&draft, &vec![127; 11000]);
    assert!(large.status.success());
    assert!(large.stdout.len() > 65536);
    let rejected = run(&create, &large.stdout);
    assert_eq!(rejected.status.code(), Some(2));
    assert_eq!(
        serde_json::from_slice::<Value>(&rejected.stdout).unwrap(),
        json!({"type":"schedule","action":"create","error":"too-large"})
    );
    assert!(!files.dir.join("job").exists());
    let small = run(&draft, "café".as_bytes());
    assert!(small.status.success());
    let created = run(&create, &small.stdout);
    assert!(created.status.success(), "{created:?}");
    assert!(files.dir.join("job").is_dir());
}
