#![cfg(unix)]
// Independent process acceptance. Existing public signed fixtures; no signer,
// network, product parser, scheduler helper, storage-format oracle or dispatch.
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::PathBuf,
    process::{Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

const URL: &str = "ws://127.0.0.1:17777/";
const NOTE_60: &str = r#"{"id":"e70d4db4b3711c26dbed7b7c10dd2710c490b02a8cd4c82f88d4508f117fbd08","pubkey":"385c3a6ec0b9d57a4330dbd6284989be5bd00e41c535f9ca39b6ae7c521b81cd","created_at":60,"kind":1,"tags":[],"content":"not a profile","sig":"ce7ce8f2eeec8e95a682144bffef3389627977548e73f8eebe603b21e0b3d2224ac86f6b5c73c9d3ab8fa00deb26d7c100f27287307033460659dc1188e4fecc"}"#;

fn event() -> Value {
    serde_json::from_str::<Value>(include_str!("../dev/publish.pinned.json")).unwrap()["fixtures"]
        [0]
    .clone()
}
fn boundary() -> String {
    // Existing verify fixture: valid 65527-byte object; 65537-byte EVENT frame.
    r#"{"id":"7a63fe0469166cba5baaae921d877e9968efd2fc041a580e217c0db22fe0a747","pubkey":"f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9","created_at":60,"kind":1,"tags":[],"content":"BOUNDARY_CONTENT_PLACEHOLDER","sig":"66e9cfebc6626fb6b5e4dd386560e1f066ae664b52328201a55cb53fd83df14ddc71a150405a89f040f86b10cc010f8cf5a223811f80be604b2e9448e8907adb"}"#.replace("BOUNDARY_CONTENT_PLACEHOLDER", &"x".repeat(65193))
}
fn max_outbound() -> String {
    // Existing publication fixture: 65526-byte object; 65536-byte EVENT frame.
    r#"{"id":"3a603da68d2e24be40d4352d63ef2f977c54072baffc7cb4f0ec933473c2cbe2","pubkey":"f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9","created_at":60,"kind":1,"tags":[],"content":"BOUNDARY_CONTENT_PLACEHOLDER","sig":"eb1f6244e1339a8a9b610fb2f3f34cb0e1c5f9122f0a2d324d9a0479140e7ff750026eaa018d147938ebf1d334adc6946049a80e622399241c6915453ae2c712"}"#.replace("BOUNDARY_CONTENT_PLACEHOLDER", &"x".repeat(65192))
}
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::var_os("SCHEDULE_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = root.join(format!(
            "schedule-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn job(&self) -> String {
        self.0.join("job").to_str().unwrap().to_owned()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove owned scratch directory");
    }
}
fn command(args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kili"));
    cmd.args(args)
        .env_remove("RUST_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}
struct Run {
    out: Output,
    delivery: std::io::Result<()>,
}
async fn run(args: &[&str], input: &[u8]) -> Run {
    timeout(Duration::from_secs(5), async {
        let mut child = command(args).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let bytes = input.to_vec();
        let writer = tokio::spawn(async move {
            stdin.write_all(&bytes).await?;
            stdin.flush().await
        });
        let out = child.wait_with_output().await.unwrap();
        Run {
            out,
            delivery: writer.await.unwrap(),
        }
    })
    .await
    .expect("CLI exceeded 5s deadline")
}
fn row(result: Run, exit: i32) -> Value {
    assert_eq!(
        result.out.status.code(),
        Some(exit),
        "schedule contract exit; stderr: {}",
        String::from_utf8_lossy(&result.out.stderr)
    );
    assert!(
        result.out.stdout.ends_with(b"\n"),
        "schedule contract requires complete JSONL record, even on rejected input"
    );
    let output = String::from_utf8(result.out.stdout).unwrap();
    assert_eq!(output.lines().count(), 1, "exactly one schedule record");
    let value = serde_json::from_str(output.trim_end()).expect("schedule JSON object");
    result
        .delivery
        .expect("complete stdin write/flush required for scored case");
    assert!(!result.out.stderr.contains(&27));
    value
}
fn summary(action: &str, state: &str, event: &Value) -> Value {
    json!({"type":"schedule", "action":action, "state":state, "id":event["id"], "error":null})
}
fn error(result: Run, action: &str, exit: i32, code: &str) {
    assert_eq!(
        row(result, exit),
        json!({"type":"schedule", "action":action, "error":code})
    );
}
fn create_args<'a>(job: &'a str, due: &'a str, expires: &'a str, urls: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "schedule",
        "create",
        "--job",
        job,
        "--due",
        due,
        "--expires",
        expires,
    ];
    args.extend_from_slice(urls);
    args
}
async fn create(job: &str, event: &Value) {
    assert_eq!(
        row(
            run(
                &create_args(job, "0", "1", &[URL]),
                event.to_string().as_bytes()
            )
            .await,
            0
        ),
        summary("create", "scheduled", event)
    );
}
async fn show(job: &str, state: &str, event: &Value, due: u64, expires: u64, urls: &[&str]) {
    assert_eq!(
        row(run(&["schedule", "show", "--job", job], b"").await, 0),
        json!({"type":"schedule", "action":"show", "state":state, "id":event["id"], "due":due, "expires":expires, "relays":urls, "event":event, "error":null})
    );
}
fn absent(job: &str) {
    assert!(
        fs::symlink_metadata(job).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "invalid input must leave job path absent"
    );
}

#[tokio::test]
async fn published_fixture_controls_verify_without_signing() {
    let large = boundary();
    assert_eq!(large.len(), 65527);
    for input in [
        event().to_string(),
        NOTE_60.to_owned(),
        max_outbound(),
        large,
    ] {
        let expected: Value = serde_json::from_str(&input).unwrap();
        assert_eq!(
            row(run(&["verify"], input.as_bytes()).await, 0),
            json!({"type":"verify", "index":1, "valid":true, "id":expected["id"], "error":null})
        );
    }
}

#[tokio::test]
async fn exact_signed_fields_restart_and_durable_idempotent_cancel() {
    let scratch = Scratch::new();
    let job = scratch.job();
    let event = event();
    let raw = serde_json::to_string_pretty(&event).unwrap();
    assert_eq!(
        row(
            run(
                &create_args(
                    &job,
                    "00060",
                    "00061",
                    &["ws://127.0.0.1:00080/", "ws://[::1]:17778/"]
                ),
                raw.as_bytes()
            )
            .await,
            0
        ),
        summary("create", "scheduled", &event)
    );
    assert!(fs::symlink_metadata(&job).unwrap().file_type().is_dir());
    for _ in 0..2 {
        show(
            &job,
            "scheduled",
            &event,
            60,
            61,
            &["ws://127.0.0.1/", "ws://[::1]:17778/"],
        )
        .await;
    }
    for _ in 0..2 {
        assert_eq!(
            row(run(&["schedule", "cancel", "--job", &job], b"").await, 0),
            summary("cancel", "cancelled", &event)
        );
        show(
            &job,
            "cancelled",
            &event,
            60,
            61,
            &["ws://127.0.0.1/", "ws://[::1]:17778/"],
        )
        .await;
    }
    error(
        run(&create_args(&job, "0", "1", &[URL]), NOTE_60.as_bytes()).await,
        "create",
        1,
        "job-exists",
    );
    show(
        &job,
        "cancelled",
        &event,
        60,
        61,
        &["ws://127.0.0.1/", "ws://[::1]:17778/"],
    )
    .await;
}

#[tokio::test]
async fn valid_create_waits_through_eof_before_persisting() {
    let scratch = Scratch::new();
    let job = scratch.job();
    let event = event();
    timeout(Duration::from_secs(5), async {
        let mut child = command(&create_args(&job, "0", "1", &[URL]))
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(event.to_string().as_bytes()).await.unwrap();
        stdin.flush().await.unwrap();
        assert!(
            timeout(Duration::from_millis(150), child.wait())
                .await
                .is_err(),
            "valid schedule create must await EOF"
        );
        absent(&job);
        drop(stdin);
        let out = child.wait_with_output().await.unwrap();
        assert_eq!(
            row(
                Run {
                    out,
                    delivery: Ok(())
                },
                0
            ),
            summary("create", "scheduled", &event)
        );
        show(&job, "scheduled", &event, 0, 1, &[URL]).await;
    })
    .await
    .expect("EOF test deadline");
}

#[tokio::test]
async fn stdin_and_outbound_byte_limits_differ() {
    let max = max_outbound();
    assert_eq!(max.len(), 65526);
    let max_event: Value = serde_json::from_str(&max).unwrap();
    let max_scratch = Scratch::new();
    let max_job = max_scratch.job();
    assert_eq!(
        row(
            run(&create_args(&max_job, "0", "1", &[URL]), max.as_bytes()).await,
            0
        ),
        summary("create", "scheduled", &max_event)
    );
    show(&max_job, "scheduled", &max_event, 0, 1, &[URL]).await;
    let scratch = Scratch::new();
    let job = scratch.job();
    let event = event();
    let raw = event.to_string();
    let exact = format!("{raw}{}", " ".repeat(65536 - raw.len()));
    assert_eq!(exact.len(), 65536);
    assert_eq!(
        row(
            run(&create_args(&job, "0", "1", &[URL]), exact.as_bytes()).await,
            0
        ),
        summary("create", "scheduled", &event)
    );
    show(&job, "scheduled", &event, 0, 1, &[URL]).await;
    for input in [format!("{exact} "), boundary()] {
        let scratch = Scratch::new();
        let job = scratch.job();
        error(
            run(&create_args(&job, "0", "1", &[URL]), input.as_bytes()).await,
            "create",
            2,
            "too-large",
        );
        absent(&job);
    }
}

#[tokio::test]
async fn oversized_stdin_drains_through_eof_without_job() {
    let scratch = Scratch::new();
    let job = scratch.job();
    timeout(Duration::from_secs(5), async {
        let mut child = command(&create_args(&job, "0", "1", &[URL]))
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(&vec![b' '; 200_000])
            .await
            .expect("oversize drain must accept complete delivery");
        stdin.flush().await.unwrap();
        assert!(
            timeout(Duration::from_millis(150), child.wait())
                .await
                .is_err(),
            "oversize input must drain through EOF"
        );
        absent(&job);
        drop(stdin);
        error(
            Run {
                out: child.wait_with_output().await.unwrap(),
                delivery: Ok(()),
            },
            "create",
            2,
            "too-large",
        );
        absent(&job);
    })
    .await
    .expect("oversize drain deadline");
}

#[tokio::test]
async fn invalid_forged_duplicate_and_trailing_input_leave_no_job() {
    let event = event();
    let raw = event.to_string();
    let mut cases = vec![
        b"".to_vec(),
        b"null".to_vec(),
        b"{".to_vec(),
        vec![255],
        format!("{raw}{raw}").into_bytes(),
        format!("[\"EVENT\",{raw}]").into_bytes(),
        raw.replacen('{', "{\"unknown_UNTRUSTED_marker\":1,", 1)
            .into_bytes(),
        raw.replacen('{', "{\"\\u0063ontent\":\"UNTRUSTED_marker\",", 1)
            .into_bytes(),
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
        cases.push(
            raw.replacen('{', &format!("{{{field:?}:{},", event[field]), 1)
                .into_bytes(),
        );
        let mut missing = event.clone();
        missing.as_object_mut().unwrap().remove(field);
        cases.push(missing.to_string().into_bytes());
    }
    for (field, changed) in [
        ("content", json!("UNTRUSTED_\u{1b}[31m_marker")),
        ("created_at", json!(1)),
        ("tags", json!([])),
        ("sig", json!("00".repeat(64))),
    ] {
        let mut forged = event.clone();
        forged[field] = changed;
        cases.push(forged.to_string().into_bytes());
    }
    for input in cases {
        let scratch = Scratch::new();
        let job = scratch.job();
        let out = run(&create_args(&job, "0", "1", &[URL]), &input).await;
        assert!(!String::from_utf8_lossy(&out.out.stderr).contains("UNTRUSTED_"));
        error(out, "create", 2, "invalid-event");
        absent(&job);
    }
}

#[tokio::test]
async fn explicit_decimal_window_preserved_and_bad_windows_rejected() {
    for (due, expires) in [(0, 1), (60, 61), (u64::MAX - 1, u64::MAX)] {
        let scratch = Scratch::new();
        let job = scratch.job();
        let event = event();
        assert_eq!(
            row(
                run(
                    &create_args(&job, &due.to_string(), &expires.to_string(), &[URL]),
                    event.to_string().as_bytes()
                )
                .await,
                0
            ),
            summary("create", "scheduled", &event)
        );
        show(&job, "scheduled", &event, due, expires, &[URL]).await;
    }
    for (due, expires) in [
        ("0", "0"),
        ("61", "60"),
        ("-1", "60"),
        ("+1", "60"),
        ("1.0", "60"),
        ("0x1", "60"),
        (" 1", "60"),
        ("", "60"),
        ("18446744073709551616", "60"),
        ("0", "18446744073709551616"),
        ("0", "-1"),
        ("0", "+1"),
        ("0", "1.0"),
    ] {
        let scratch = Scratch::new();
        let job = scratch.job();
        error(
            run(&create_args(&job, due, expires, &[URL]), NOTE_60.as_bytes()).await,
            "create",
            2,
            "invalid-policy",
        );
        absent(&job);
    }
}

#[tokio::test]
async fn destination_policy_requires_explicit_distinct_loopback_urls() {
    let mut cases = vec![
        vec![],
        vec![URL, URL],
        vec!["ws://127.0.0.1:80/", "ws://127.0.0.1:00080/"],
        vec!["ws://localhost:17777/"],
        vec!["wss://127.0.0.1:17777/"],
        vec!["wss://first.example.org/"],
        vec!["ws://127.0.0.1/"],
        vec!["ws://user:pass@127.0.0.1:17777/"],
        vec!["ws://127.0.0.1:17777/path"],
        vec!["ws://127.0.0.1:17777/?q=x"],
        vec!["ws://127.0.0.1:17777/#x"],
        vec!["ws://192.0.2.1:17777/"],
    ];
    let nine: Vec<_> = (17001..=17009)
        .map(|p| format!("ws://127.0.0.1:{p}/"))
        .collect();
    cases.push(nine.iter().map(String::as_str).collect());
    for urls in cases {
        let scratch = Scratch::new();
        let job = scratch.job();
        error(
            run(&create_args(&job, "0", "1", &urls), NOTE_60.as_bytes()).await,
            "create",
            2,
            "invalid-policy",
        );
        absent(&job);
    }
    let scratch = Scratch::new();
    let job = scratch.job();
    let urls: Vec<_> = nine[..8].iter().map(String::as_str).collect();
    let event: Value = serde_json::from_str(NOTE_60).unwrap();
    assert_eq!(
        row(
            run(&create_args(&job, "0", "1", &urls), NOTE_60.as_bytes()).await,
            0
        ),
        summary("create", "scheduled", &event)
    );
    show(&job, "scheduled", &event, 0, 1, &urls).await;
}

#[tokio::test]
async fn no_replacement_for_existing_path_or_competing_creation() {
    for kind in ["directory", "file", "symlink"] {
        let scratch = Scratch::new();
        let job = scratch.job();
        let sentinel = scratch.0.join("sentinel");
        fs::write(&sentinel, b"keep").unwrap();
        match kind {
            "directory" => {
                fs::create_dir(&job).unwrap();
                fs::write(PathBuf::from(&job).join("sentinel"), b"keep").unwrap();
            }
            "file" => fs::write(&job, b"keep").unwrap(),
            _ => symlink(&sentinel, &job).unwrap(),
        }
        error(
            run(&create_args(&job, "0", "1", &[URL]), NOTE_60.as_bytes()).await,
            "create",
            1,
            "job-exists",
        );
        assert_eq!(fs::read(&sentinel).unwrap(), b"keep");
        match kind {
            "directory" => {
                assert_eq!(
                    fs::read(PathBuf::from(&job).join("sentinel")).unwrap(),
                    b"keep"
                );
                assert_eq!(fs::read_dir(&job).unwrap().count(), 1);
            }
            "file" => assert_eq!(fs::read(&job).unwrap(), b"keep"),
            _ => assert_eq!(fs::read_link(&job).unwrap(), sentinel),
        }
    }
    let scratch = Scratch::new();
    let job = scratch.job();
    let first = event();
    let second: Value = serde_json::from_str(NOTE_60).unwrap();
    let args = create_args(&job, "0", "1", &[URL]);
    let first_input = first.to_string();
    let (a, b) = tokio::join!(
        run(&args, first_input.as_bytes()),
        run(&args, NOTE_60.as_bytes())
    );
    let winner = match (a.out.status.code(), b.out.status.code()) {
        (Some(0), Some(1)) => {
            assert_eq!(row(a, 0), summary("create", "scheduled", &first));
            error(b, "create", 1, "job-exists");
            first
        }
        (Some(1), Some(0)) => {
            error(a, "create", 1, "job-exists");
            assert_eq!(row(b, 0), summary("create", "scheduled", &second));
            second
        }
        other => panic!("one exclusive create must win; observed {other:?}"),
    };
    show(&job, "scheduled", &winner, 0, 1, &[URL]).await;
}

#[tokio::test]
async fn explicit_job_and_private_existing_parent_required() {
    let scratch = Scratch::new();
    let job = scratch.job();
    for action in ["show", "cancel"] {
        error(
            run(&["schedule", action, "--job", &job], b"").await,
            action,
            1,
            "job-missing",
        );
        absent(&job);
        error(
            run(&["schedule", action], b"").await,
            action,
            2,
            "invalid-arguments",
        );
    }
    let args = create_args(&job, "0", "1", &[URL]);
    for flag in ["--job", "--due", "--expires"] {
        let mut missing = args.clone();
        let index = missing.iter().position(|a| *a == flag).unwrap();
        missing.drain(index..index + 2);
        error(
            run(&missing, NOTE_60.as_bytes()).await,
            "create",
            2,
            "invalid-arguments",
        );
        let mut repeated = args.clone();
        repeated.extend_from_slice(&[flag, args[index + 1]]);
        error(
            run(&repeated, NOTE_60.as_bytes()).await,
            "create",
            2,
            "invalid-arguments",
        );
        absent(&job);
    }
    let missing_parent = scratch.0.join("missing").join("job");
    error(
        run(
            &create_args(missing_parent.to_str().unwrap(), "0", "1", &[URL]),
            NOTE_60.as_bytes(),
        )
        .await,
        "create",
        1,
        "storage-failed",
    );
    absent(missing_parent.to_str().unwrap());
    fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o755)).unwrap();
    error(
        run(&args, NOTE_60.as_bytes()).await,
        "create",
        2,
        "invalid-policy",
    );
    absent(&job);
}

#[tokio::test]
async fn unreadable_job_is_failure_and_never_replaced_by_cancel() {
    let scratch = Scratch::new();
    let job = scratch.job();
    fs::DirBuilder::new().mode(0o700).create(&job).unwrap();
    let sentinel = PathBuf::from(&job).join("unrecognized");
    fs::write(&sentinel, b"UNTRUSTED_\x1b_marker").unwrap();
    for action in ["show", "cancel"] {
        error(
            run(&["schedule", action, "--job", &job], b"").await,
            action,
            1,
            "invalid-job",
        );
        assert_eq!(fs::read(&sentinel).unwrap(), b"UNTRUSTED_\x1b_marker");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn failed_stdout_never_reports_success() {
    let scratch = Scratch::new();
    let job = scratch.job();
    let event = event();
    create(&job, &event).await;
    timeout(Duration::from_secs(5), async {
        let mut cmd = command(&["schedule", "show", "--job", &job]);
        cmd.stdout(
            fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        );
        let mut child = cmd.spawn().unwrap();
        drop(child.stdin.take());
        assert_eq!(child.wait().await.unwrap().code(), Some(1));
    })
    .await
    .expect("failed output deadline");
    show(&job, "scheduled", &event, 0, 1, &[URL]).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn sigint_before_eof_leaves_no_job() {
    let scratch = Scratch::new();
    let job = scratch.job();
    let mut child = command(&[
        "schedule",
        "create",
        "--job",
        &job,
        "--due",
        "0",
        "--expires",
        "1",
        URL,
    ])
    .spawn()
    .unwrap();
    let mut writer = child.stdin.take().unwrap();
    writer
        .write_all(event().to_string().as_bytes())
        .await
        .unwrap();
    writer.flush().await.unwrap();
    let pid = child.id().unwrap();
    // Observe installed SIGINT handler, never infer readiness from elapsed sleep.
    timeout(Duration::from_secs(3), async {
        loop {
            let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
            let caught = status
                .lines()
                .find_map(|line| line.strip_prefix("SigCgt:\t"))
                .unwrap();
            if u64::from_str_radix(caught.trim(), 16).unwrap() & 2 != 0 {
                break;
            }
            assert!(child.try_wait().unwrap().is_none());
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!PathBuf::from(&job).exists());
    assert!(
        std::process::Command::new("kill")
            .args(["-INT", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    let out = timeout(Duration::from_secs(2), child.wait_with_output())
        .await
        .expect("SIGINT must exit with stdin held open")
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({"type":"schedule", "action":"create", "error":"storage-failed"})
    );
    assert_eq!(out.stderr, b"kili: schedule storage-failed\n");
    assert!(!PathBuf::from(&job).exists());
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
    drop(writer);
}
