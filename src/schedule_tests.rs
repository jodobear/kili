use super::*;
use crate::process_test::GuardedSpawn;
use std::sync::atomic::{AtomicUsize, Ordering};
// Production closes the locked directory before returning. Before reusing
// that job, let every concurrent child finish releasing inherited descriptors.
pub(super) async fn job_closed() {
    crate::process_test::retire(|| ()).await;
}

pub(super) struct Scratch(pub(super) PathBuf);
impl Scratch {
    pub(super) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "schedule-commit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn job() -> Job {
    let fixture: Value = serde_json::from_str(include_str!("../dev/publish.pinned.json")).unwrap();
    Job {
        due: 60,
        expires: 61,
        relays: vec!["ws://127.0.0.1/".into()],
        state: "cancelled".into(),
        attempt: None,
        attempts: None,
        deferred: None,
        event: checked_event(fixture["fixtures"][0].to_string().as_bytes()).unwrap(),
    }
}
#[test]
fn occupied_temps_never_overwritten_or_followed() {
    for symlinks in [false, true] {
        let scratch = Scratch::new();
        let dir = private_dir(&scratch.0).unwrap();
        let state = scratch.0.join("state.json");
        fs::write(&state, b"prior commit").unwrap();
        let sentinel = scratch.0.join("sentinel");
        fs::write(&sentinel, b"keep").unwrap();
        for index in 0..16 {
            let path = scratch
                .0
                .join(format!("next-{}-{index}", std::process::id()));
            if symlinks {
                std::os::unix::fs::symlink(&sentinel, &path).unwrap();
            } else {
                fs::write(path, b"keep").unwrap();
            }
        }
        assert_eq!(commit(&scratch.0, &dir, &job()), Err("storage-failed"));
        assert_eq!(fs::read(state).unwrap(), b"prior commit");
        assert_eq!(fs::read(sentinel).unwrap(), b"keep");
        for index in 0..16 {
            assert_eq!(
                fs::read(
                    scratch
                        .0
                        .join(format!("next-{}-{index}", std::process::id()))
                )
                .unwrap(),
                b"keep"
            );
        }
    }
}
#[test]
fn failed_rename_preserves_prior_path_and_abandoned_temp() {
    let scratch = Scratch::new();
    let dir = private_dir(&scratch.0).unwrap();
    let state = scratch.0.join("state.json");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("sentinel"), b"keep").unwrap();
    assert_eq!(commit(&scratch.0, &dir, &job()), Err("storage-failed"));
    assert_eq!(fs::read(state.join("sentinel")).unwrap(), b"keep");
    let temp = scratch.0.join(format!("next-{}-0", std::process::id()));
    assert_eq!(fs::read(temp).unwrap(), job().bytes().unwrap());
    assert_eq!(Job::read(&scratch.0).err(), Some("invalid-job"));
}

fn run_options(path: PathBuf, relay: String, event: &Event) -> Options {
    Options {
        action: "run".into(),
        job: path,
        due: 0,
        expires: 0,
        relays: vec![relay],
        allow_id: Some(event.id.clone()),
        timeout: 300,
        deferred: false,
        signer: None,
    }
}
fn scheduled(scratch: &Scratch, relay: String, due: u64, expires: u64) -> Options {
    let mut job = job();
    job.due = due;
    job.expires = expires;
    job.relays = vec![relay.clone()];
    job.state = "scheduled".into();
    let path = scratch.0.join("job");
    DirBuilder::new().mode(0o700).create(&path).unwrap();
    commit(&path, &private_dir(&path).unwrap(), &job).unwrap();
    run_options(path, relay, &job.event)
}
async fn no_contact(listener: &tokio::net::TcpListener) {
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn exact_window_edges_rechecked_after_selection_and_durable_start() {
    use futures::{SinkExt, StreamExt};
    use std::{cell::Cell, rc::Rc};
    for stage in [Stage::Selected, Stage::Durable] {
        for (time, expected) in [
            (59, Some("not-due")),
            (60, None),
            (60_000, None),
            (60_001, Some("expired")),
        ] {
            let scratch = Scratch::new();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let opts = scheduled(
                &scratch,
                format!("ws://{}/", listener.local_addr().unwrap()),
                60,
                60_001,
            );
            let clock = Rc::new(Cell::new(60));
            let changed = clock.clone();
            let mut execution = Execution {
                clock: Some(Box::new(move || Ok(clock.get()))),
                checkpoint: Some(Box::new(move |at| {
                    if at == stage {
                        changed.set(time);
                    }
                    Ok(())
                })),
                ..Default::default()
            };
            let original = Job::read(&opts.job).unwrap().bytes().unwrap();
            let peer = async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let frame = ws.next().await.unwrap().unwrap();
                let sent: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                let event: Value =
                    serde_json::from_str(include_str!("../dev/publish.pinned.json")).unwrap();
                assert_eq!(sent, json!(["EVENT", event["fixtures"][0]]));
                ws.send(tokio_tungstenite::tungstenite::Message::Text(
                    json!(["OK", event["fixtures"][0]["id"], true, "saved"])
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
                while let Some(Ok(frame)) = ws.next().await {
                    if frame.is_close() {
                        break;
                    }
                }
            };
            if let Some(error) = expected {
                assert_eq!(
                    dispatch_with(&opts, &mut execution).await.unwrap_err(),
                    error
                );
                no_contact(&listener).await;
                let loaded = Job::read(&opts.job).unwrap();
                if stage == Stage::Selected {
                    assert_eq!(loaded.bytes().unwrap(), original);
                } else {
                    assert_eq!(loaded.attempt.unwrap().outcome, "unknown");
                }
            } else {
                let (row, _) = tokio::join!(dispatch_with(&opts, &mut execution), peer);
                assert_eq!(row.unwrap()["outcome"], "accepted");
                assert_eq!(
                    Job::read(&opts.job).unwrap().event.created_at,
                    job().event.created_at
                );
            }
        }
    }
}
#[tokio::test]
async fn permission_revocation_at_both_barriers_prevents_contact() {
    use std::os::unix::fs::PermissionsExt;
    for stage in [Stage::Selected, Stage::Durable] {
        for which in ["parent", "job", "state"] {
            let scratch = Scratch::new();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let opts = scheduled(
                &scratch,
                format!("ws://{}/", listener.local_addr().unwrap()),
                0,
                u64::MAX,
            );
            let path = match which {
                "parent" => scratch.0.clone(),
                "job" => opts.job.clone(),
                _ => opts.job.join("state.json"),
            };
            let revoke = path.clone();
            let mut execution = Execution {
                checkpoint: Some(Box::new(move |at| {
                    if at == stage {
                        fs::set_permissions(&revoke, fs::Permissions::from_mode(0o755)).unwrap();
                    }
                    Ok(())
                })),
                ..Default::default()
            };
            assert!(dispatch_with(&opts, &mut execution).await.is_err());
            no_contact(&listener).await;
            fs::set_permissions(
                path,
                fs::Permissions::from_mode(if which == "state" { 0o600 } else { 0o700 }),
            )
            .unwrap();
            let loaded = Job::read(&opts.job).unwrap();
            assert_eq!(loaded.attempt.is_some(), stage == Stage::Durable);
            if let Some(attempt) = loaded.attempt {
                assert_eq!(attempt.outcome, "unknown");
            }
        }
    }
}
#[tokio::test]
async fn terminal_write_failure_keeps_durable_unknown() {
    use futures::{SinkExt, StreamExt};
    let scratch = Scratch::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let opts = scheduled(
        &scratch,
        format!("ws://{}/", listener.local_addr().unwrap()),
        0,
        u64::MAX,
    );
    let path = opts.job.clone();
    let mut execution = Execution {
        checkpoint: Some(Box::new(move |stage| {
            if stage == Stage::Observed("accepted") {
                for index in 0..16 {
                    fs::write(
                        path.join(format!("next-{}-{index}", std::process::id())),
                        b"occupied",
                    )
                    .unwrap();
                }
            }
            Ok(())
        })),
        ..Default::default()
    };
    let peer = async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let sent: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        ws.send(tokio_tungstenite::tungstenite::Message::Text(
            json!(["OK", sent[1]["id"], true, "ack"]).to_string().into(),
        ))
        .await
        .unwrap();
        while let Some(Ok(frame)) = ws.next().await {
            if frame.is_close() {
                break;
            }
        }
    };
    let (result, _) = tokio::join!(dispatch_with(&opts, &mut execution), peer);
    assert_eq!(result.unwrap_err(), "storage-failed");
    assert_eq!(
        Job::read(&opts.job).unwrap().attempt.unwrap().outcome,
        "unknown"
    );
    job_closed().await;
    assert_eq!(dispatch(&opts).await.unwrap_err(), "already-attempted");
    no_contact(&listener).await;
}

// Separate test executable only. Production binary has no hook argv/env path.
#[test]
#[ignore = "invoked only by crash barrier test with owned job"]
fn crash_child() {
    let path = PathBuf::from(std::env::var_os("G2_TEST_JOB").unwrap());
    let mode = std::env::var("G2_TEST_MODE").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    if mode == "show" || mode == "rerun" {
        let args = if mode == "show" {
            vec!["show".into(), "--job".into(), path.to_str().unwrap().into()]
        } else {
            let job = Job::read(&path).unwrap();
            vec![
                "run".into(),
                "--job".into(),
                path.to_str().unwrap().into(),
                "--allow-id".into(),
                job.event.id,
                "--timeout-ms".into(),
                "300".into(),
                job.relays[0].clone(),
            ]
        };
        std::process::exit(runtime.block_on(execute(args)));
    }
    let job = Job::read(&path).unwrap();
    let opts = run_options(path, job.relays[0].clone(), &job.event);
    let target = if mode == "durable" {
        Stage::Durable
    } else {
        Stage::Observed("accepted")
    };
    let mut execution = Execution {
        checkpoint: Some(Box::new(move |stage| {
            if stage == target {
                println!("G2_BARRIER");
                std::io::stdout().flush().unwrap();
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).unwrap();
                panic!("barrier released without kill");
            }
            Ok(())
        })),
        ..Default::default()
    };
    runtime
        .block_on(dispatch_with(&opts, &mut execution))
        .unwrap();
    panic!("crash barrier missed");
}
#[tokio::test]
async fn sigkill_at_durable_start_and_after_matching_ack_never_resends() {
    use futures::{SinkExt, StreamExt};
    use std::{process::Stdio, time::Duration};
    use tokio::io::{AsyncBufReadExt, BufReader};
    for mode in ["durable", "observed"] {
        let scratch = Scratch::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let opts = scheduled(
            &scratch,
            format!("ws://{}/", listener.local_addr().unwrap()),
            0,
            u64::MAX,
        );
        let command = |mode: &str| {
            let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
            cmd.args([
                "--exact",
                "schedule::tests::crash_child",
                "--ignored",
                "--nocapture",
            ])
            .env("G2_TEST_JOB", &opts.job)
            .env("G2_TEST_MODE", mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
            cmd
        };
        let (mut child, startup) = command(mode).guarded_spawn().await.unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let barrier = async {
            loop {
                let line = lines.next_line().await.unwrap().expect("child alive");
                if line == "G2_BARRIER" {
                    break;
                }
            }
        };
        let peer = async {
            if mode == "observed" {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let sent: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                let fixture: Value =
                    serde_json::from_str(include_str!("../dev/publish.pinned.json")).unwrap();
                assert_eq!(sent, json!(["EVENT", fixture["fixtures"][0]]));
                ws.send(tokio_tungstenite::tungstenite::Message::Text(
                    json!(["OK", sent[1]["id"], true, "observed ack"])
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
                while let Some(Ok(frame)) = ws.next().await {
                    if frame.is_close() {
                        break;
                    }
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(barrier, peer);
        })
        .await
        .unwrap();
        drop(startup);
        child.kill().await.unwrap(); // Tokio kill sends SIGKILL and reaps.
        let shown = command("show").guarded_output().await.unwrap();
        assert!(shown.status.success());
        let output = String::from_utf8(shown.stdout).unwrap();
        let row: Value = output
            .lines()
            .find_map(|line| serde_json::from_str::<Value>(line).ok())
            .unwrap();
        assert_eq!(row["state"], "attempted");
        assert_eq!(
            row["attempt"],
            json!({"relay":opts.relays[0], "outcome":"unknown", "message":null})
        );
        let rerun = command("rerun").guarded_output().await.unwrap();
        assert_eq!(rerun.status.code(), Some(1));
        assert!(
            String::from_utf8(rerun.stdout)
                .unwrap()
                .contains("already-attempted")
        );
        no_contact(&listener).await;
    }
}
