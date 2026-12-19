use super::*;
use crate::process_test::GuardedSpawn;
use futures::{FutureExt, SinkExt, StreamExt};
use std::{
    cell::Cell,
    os::unix::fs::PermissionsExt,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::net::TcpListener;
struct Trial {
    path: PathBuf,
    opts: Options,
    peers: Vec<std::sync::Arc<TcpListener>>,
}
impl Trial {
    async fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "g3-transitions-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        let mut peers = Vec::new();
        for _ in 0..3 {
            peers.push(std::sync::Arc::new(
                TcpListener::bind("127.0.0.1:0").await.unwrap(),
            ));
        }
        let relays: Vec<_> = peers
            .iter()
            .map(|p| format!("ws://{}/", p.local_addr().unwrap()))
            .collect();
        let fixture: Value =
            serde_json::from_str(include_str!("../dev/publish.pinned.json")).unwrap();
        let event = checked_event(fixture["fixtures"][0].to_string().as_bytes()).unwrap();
        let job = path.join("job");
        DirBuilder::new().mode(0o700).create(&job).unwrap();
        commit(
            &job,
            &private_dir(&job).unwrap(),
            &Job {
                due: 60,
                expires: 120,
                relays: relays.clone(),
                state: "scheduled".into(),
                event: event.clone(),
                attempt: None,
                attempts: None,
                deferred: None,
            },
        )
        .unwrap();
        let opts = Options {
            action: "run".into(),
            job,
            due: 0,
            expires: 0,
            relays,
            allow_id: Some(event.id),
            timeout: 300,
            deferred: false,
            signer: None,
        };
        Self { path, opts, peers }
    }
    fn execution(&self) -> Execution {
        Execution {
            clock: Some(Box::new(|| Ok(60))),
            ..Default::default()
        }
    }
    fn snapshot(&self, expected: &[&str]) {
        let job = Job::read(&self.opts.job).unwrap();
        let fixture: Value =
            serde_json::from_str(include_str!("../dev/publish.pinned.json")).unwrap();
        assert_eq!(
            serde_json::to_value(&job.event).unwrap(),
            fixture["fixtures"][0]
        );
        if let Some(attempts) = &job.attempts {
            for attempt in attempts {
                assert_eq!(
                    attempt.message.as_deref(),
                    if attempt.outcome == "accepted" {
                        Some("exact\\text\u{7f}\u{85}")
                    } else {
                        None
                    }
                );
            }
        }
        if expected.is_empty() {
            assert_eq!(job.state, "scheduled");
            assert!(job.attempts.is_none());
        } else {
            assert_eq!(
                job.attempts
                    .unwrap()
                    .iter()
                    .map(|a| a.outcome.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }
    async fn run(&self, execution: &mut Execution, contacts: usize) -> Result<Value> {
        let server = async {
            for p in &self.peers[..contacts] {
                acknowledge(p, || {}).await;
            }
        };
        let (result, _) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(dispatch_with(&self.opts, execution), server)
        })
        .await
        .unwrap();
        for (at, p) in self.peers.iter().enumerate().skip(contacts) {
            assert!(
                tokio::time::timeout(Duration::from_millis(10), p.accept())
                    .await
                    .is_err(),
                "refused peer at index {at} contacted"
            );
        }
        result
    }
}
impl Drop for Trial {
    fn drop(&mut self) {
        fs::set_permissions(&self.path, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&self.path).unwrap();
    }
}
async fn acknowledge(p: &TcpListener, after_receipt: impl FnOnce()) {
    let (socket, _) = p.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
    let sent: Value =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    let fixture: Value = serde_json::from_str(include_str!("../dev/publish.pinned.json")).unwrap();
    assert_eq!(sent, json!(["EVENT", fixture["fixtures"][0]]));
    after_receipt();
    let _ = ws
        .send(tokio_tungstenite::tungstenite::Message::Text(
            json!(["OK", sent[1]["id"], true, "exact\\text\u{7f}\u{85}"])
                .to_string()
                .into(),
        ))
        .await;
    while let Some(Ok(frame)) = ws.next().await {
        if frame.is_close() {
            break;
        }
    }
}
fn partial(index: usize, reserved: bool, terminal: bool) -> Vec<&'static str> {
    let mut out = vec!["unstarted"; 3];
    out[..index].fill("accepted");
    if reserved {
        out[index] = if terminal { "accepted" } else { "unknown" };
    }
    if index == 0 && !reserved {
        out.clear();
    }
    out
}
#[tokio::test]
async fn clock_boundaries_and_failures_at_both_indices_before_and_after_reservation() {
    for index in 0..3 {
        for durable in [false, true] {
            for (time, error) in [
                (59, Some("not-due")),
                (60, None),
                (119, None),
                (120, Some("expired")),
                (0, Some("storage-failed")),
            ] {
                let t = Trial::new().await;
                let mut execution = t.execution();
                let clock = Rc::new(Cell::new(60));
                let current = clock.clone();
                execution.clock = Some(Box::new(move || {
                    if current.get() == 0 {
                        Err("storage-failed")
                    } else {
                        Ok(current.get())
                    }
                }));
                execution.checkpoint = Some(Box::new(move |stage| {
                    if stage
                        == if durable {
                            Stage::PeerDurable(index)
                        } else {
                            Stage::PeerSelected(index)
                        }
                    {
                        clock.set(time);
                    }
                    Ok(())
                }));
                let result = t
                    .run(&mut execution, if error.is_some() { index } else { 3 })
                    .await;
                if let Some(error) = error {
                    assert_eq!(result.unwrap_err(), error);
                    t.snapshot(&partial(index, durable, false));
                } else {
                    assert!(result.is_ok());
                    t.snapshot(&["accepted"; 3]);
                }
            }
        }
    }
}
#[tokio::test]
async fn permissions_content_identity_and_grant_rechecked_at_both_indices() {
    for index in 0..3 {
        for durable in [false, true] {
            for fault in ["parent", "job", "state", "content", "grant", "identity"] {
                let t = Trial::new().await;
                let mut execution = t.execution();
                let path = t.opts.job.clone();
                let parent = t.path.clone();
                execution.checkpoint = Some(Box::new(move |stage| {
                    if stage
                        == if durable {
                            Stage::PeerDurable(index)
                        } else {
                            Stage::PeerSelected(index)
                        }
                    {
                        match fault {
                            "parent" => {
                                fs::set_permissions(&parent, fs::Permissions::from_mode(0o755))
                                    .unwrap()
                            }
                            "job" => fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
                                .unwrap(),
                            "state" => fs::set_permissions(
                                path.join("state.json"),
                                fs::Permissions::from_mode(0o644),
                            )
                            .unwrap(),
                            "identity" => {
                                fs::rename(&path, parent.join("held")).unwrap();
                                DirBuilder::new().mode(0o700).create(&path).unwrap();
                                fs::copy(parent.join("held/state.json"), path.join("state.json"))
                                    .unwrap();
                            }
                            _ => {
                                let mut job = Job::read(&path).unwrap();
                                if fault == "grant" {
                                    job.relays.swap(0, 1);
                                } else {
                                    job.event.content.push('x');
                                }
                                fs::write(path.join("state.json"), job.bytes().unwrap()).unwrap();
                            }
                        }
                    }
                    Ok(())
                }));
                let error = t.run(&mut execution, index).await.unwrap_err();
                assert_eq!(
                    error,
                    match fault {
                        "parent" | "job" => "invalid-policy",
                        "identity" => "storage-failed",
                        _ => "invalid-job",
                    }
                );
                for p in [&t.path, &t.opts.job] {
                    fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
                }
                fs::set_permissions(
                    t.opts.job.join("state.json"),
                    fs::Permissions::from_mode(0o600),
                )
                .unwrap();
                if !matches!(fault, "content" | "grant") {
                    t.snapshot(&partial(index, durable, false));
                }
            }
        }
    }
}
#[tokio::test]
async fn commit_faults_keep_complete_snapshots_and_stop_dispatch() {
    for index in 0..3 {
        for terminal in [false, true] {
            for fault in [
                CommitStage::Write,
                CommitStage::FileSync,
                CommitStage::Rename,
                CommitStage::DirectorySync,
            ] {
                let t = Trial::new().await;
                let mut execution = t.execution();
                execution.checkpoint = Some(Box::new(move |stage| {
                    if stage == Stage::PeerCommit(index, terminal, fault) {
                        Err("storage-failed")
                    } else {
                        Ok(())
                    }
                }));
                assert_eq!(
                    t.run(&mut execution, index + usize::from(terminal))
                        .await
                        .unwrap_err(),
                    "storage-failed"
                );
                let post = fault == CommitStage::DirectorySync;
                t.snapshot(&partial(index, terminal || post, terminal && post));
            }
        }
    }
}
#[tokio::test]
async fn save_barrier_retains_owner_and_next_peer_untouched() {
    let t = Trial::new().await;
    let mut execution = t.execution();
    let path = t.opts.job.clone();
    let next = t.peers[1].clone();
    execution.checkpoint = Some(Box::new(move |stage| {
        if stage == Stage::PeerCommit(0, true, CommitStage::DirectorySync)
            || stage == Stage::PeerSaved(0)
        {
            assert!(
                next.accept().now_or_never().is_none(),
                "contact before saved result"
            );
            let dir = private_dir(&path).unwrap();
            assert!(dir.try_lock().is_err());
            for action in ["show", "cancel"] {
                let opts = options(&[action.into(), "--job".into(), path.to_str().unwrap().into()])
                    .unwrap();
                assert_eq!(store(&opts, None).unwrap_err(), "storage-failed");
            }
            let job = Job::read(&path).unwrap();
            assert_eq!(job.attempts.unwrap()[0].outcome, "accepted");
        }
        Ok(())
    }));
    assert!(t.run(&mut execution, 3).await.is_ok());
}
#[tokio::test]
async fn stop_transitions_and_cleanup_precedence_at_both_indices() {
    for index in 0..3 {
        for stage in [
            Stage::PeerSelected(index),
            Stage::PeerDurable(index),
            Stage::PeerObserved(index, "accepted"),
            Stage::PeerSaved(index),
        ] {
            for failure in [false, true] {
                let t = Trial::new().await;
                let mut execution = t.execution();
                let (tx, rx) = tokio::sync::oneshot::channel();
                let mut tx = Some(tx);
                execution.stop = Some(
                    async move {
                        let _ = rx.await;
                    }
                    .boxed()
                    .shared(),
                );
                execution.checkpoint = Some(Box::new(move |at| {
                    if at == stage {
                        tx.take().unwrap().send(()).unwrap();
                    }
                    if failure && at == Stage::PeerCleanup(index) {
                        Err("storage-failed")
                    } else {
                        Ok(())
                    }
                }));
                let active = matches!(stage, Stage::PeerObserved(..) | Stage::PeerSaved(_));
                assert_eq!(
                    t.run(&mut execution, index + usize::from(active))
                        .await
                        .unwrap_err(),
                    if failure && active {
                        "storage-failed"
                    } else {
                        "interrupted"
                    }
                );
                t.snapshot(&partial(index, stage != Stage::PeerSelected(index), active));
            }
        }
    }
}
#[tokio::test]
async fn active_window_change_drains_ack_then_stops_suffix() {
    for index in 0..3 {
        let t = Trial::new().await;
        let mut execution = t.execution();
        let clock = Rc::new(Cell::new(60));
        let current = clock.clone();
        execution.clock = Some(Box::new(move || Ok(current.get())));
        let server = async {
            for p in &t.peers[..index] {
                acknowledge(p, || {}).await;
            }
            acknowledge(&t.peers[index], || clock.set(120)).await;
        };
        let (result, ()) = tokio::join!(dispatch_with(&t.opts, &mut execution), server);
        assert_eq!(result.unwrap_err(), "expired");
        t.snapshot(&partial(index, true, true));
        for p in &t.peers[index + 1..] {
            assert!(p.accept().now_or_never().is_none());
        }
    }
}
#[test]
fn otherwise_valid_state_plus_whitespace_exercises_size_ceiling() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let t = runtime.block_on(Trial::new());
    let mut job = Job::read(&t.opts.job).unwrap();
    job.state = "attempted".into();
    job.attempts = Some(vec![
        Attempt {
            outcome: "unknown".into(),
            message: None,
        },
        Attempt {
            outcome: "unstarted".into(),
            message: None,
        },
        Attempt {
            outcome: "unstarted".into(),
            message: None,
        },
    ]);
    let mut bytes = job.bytes().unwrap();
    bytes.resize(MULTI_LIMIT as usize, b' ');
    let path = t.opts.job.join("state.json");
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        Job::read(&t.opts.job).unwrap().bytes().unwrap(),
        job.bytes().unwrap()
    );
    bytes.push(b' ');
    fs::write(&path, &bytes).unwrap();
    assert_eq!(Job::read(&t.opts.job).err(), Some("invalid-job"));
}
#[tokio::test]
async fn active_permission_change_and_ack_stop_race_stop_suffix() {
    for index in 0..3 {
        for mode in ["parent", "job", "state", "stop"] {
            let t = Trial::new().await;
            let mut execution = t.execution();
            let (tx, rx) = tokio::sync::oneshot::channel();
            let mut tx = Some(tx);
            execution.stop = Some(
                async move {
                    let _ = rx.await;
                }
                .boxed()
                .shared(),
            );
            let path = match mode {
                "parent" => t.path.clone(),
                "job" => t.opts.job.clone(),
                _ => t.opts.job.join("state.json"),
            };
            let server = async {
                for p in &t.peers[..index] {
                    acknowledge(p, || {}).await;
                }
                acknowledge(&t.peers[index], || {
                    if mode == "stop" {
                        tx.take().unwrap().send(()).unwrap();
                    } else {
                        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
                    }
                })
                .await;
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(dispatch_with(&t.opts, &mut execution), server)
            })
            .await
            .unwrap();
            assert_eq!(
                result.unwrap_err(),
                match mode {
                    "parent" | "job" => "invalid-policy",
                    "state" => "invalid-job",
                    _ => "interrupted",
                }
            );
            fs::set_permissions(
                &path,
                fs::Permissions::from_mode(if mode == "state" || mode == "stop" {
                    0o600
                } else {
                    0o700
                }),
            )
            .unwrap();
            let loaded = Job::read(&t.opts.job).unwrap();
            let attempts = loaded.attempts.unwrap();
            assert!(attempts[..index].iter().all(|a| a.outcome == "accepted"));
            assert!(if mode == "stop" {
                matches!(attempts[index].outcome.as_str(), "accepted" | "unknown")
            } else {
                attempts[index].outcome == "unknown"
            });
            assert!(
                attempts[index + 1..]
                    .iter()
                    .all(|a| a.outcome == "unstarted")
            );
            for p in &t.peers[index + 1..] {
                assert!(p.accept().now_or_never().is_none());
            }
        }
    }
}
#[test]
#[ignore = "owned G3 crash-barrier child only"]
fn crash_child() {
    let path = PathBuf::from(std::env::var_os("G3_TEST_JOB").unwrap());
    let mode = std::env::var("G3_TEST_MODE").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let job = Job::read(&path).unwrap();
    if matches!(mode.as_str(), "show" | "run" | "cancel") {
        let mut args = vec![mode.clone(), "--job".into(), path.to_str().unwrap().into()];
        if mode == "run" {
            args.extend([
                "--allow-id".into(),
                job.event.id,
                "--timeout-ms".into(),
                "300".into(),
            ]);
            args.extend(job.relays);
        }
        std::process::exit(runtime.block_on(execute(args)));
    }
    let index: usize = std::env::var("G3_TEST_INDEX").unwrap().parse().unwrap();
    let opts = Options {
        action: "run".into(),
        job: path,
        due: 0,
        expires: 0,
        relays: job.relays,
        allow_id: Some(job.event.id),
        timeout: 300,
        deferred: false,
        signer: None,
    };
    let target = if mode == "durable" {
        Stage::PeerDurable(index)
    } else {
        Stage::PeerObserved(index, "accepted")
    };
    let mut execution = Execution {
        clock: Some(Box::new(|| Ok(60))),
        checkpoint: Some(Box::new(move |stage| {
            if stage == target {
                println!("G3_BARRIER");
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
    panic!("barrier missed");
}
#[tokio::test]
async fn killed_after_reservation_and_observed_ack_at_both_indices_never_restarts() {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, BufReader};
    for index in 0..3 {
        for mode in ["durable", "observed"] {
            let t = Trial::new().await;
            let command = |mode: &str| {
                let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
                cmd.args([
                    "--exact",
                    "schedule::multi_tests::crash_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env("G3_TEST_JOB", &t.opts.job)
                .env("G3_TEST_MODE", mode)
                .env("G3_TEST_INDEX", index.to_string())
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
                    if lines.next_line().await.unwrap().expect("live child") == "G3_BARRIER" {
                        break;
                    }
                }
            };
            let peer = async {
                for p in &t.peers[..index + usize::from(mode == "observed")] {
                    acknowledge(p, || {}).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(barrier, peer);
            })
            .await
            .unwrap();
            drop(startup);
            tokio::time::timeout(Duration::from_secs(3), child.kill())
                .await
                .unwrap()
                .unwrap();
            let shown =
                tokio::time::timeout(Duration::from_secs(3), command("show").guarded_output())
                    .await
                    .unwrap()
                    .unwrap();
            assert!(shown.status.success());
            let row: Value = String::from_utf8(shown.stdout)
                .unwrap()
                .lines()
                .find_map(|l| serde_json::from_str(l).ok())
                .unwrap();
            assert_eq!(row["attempts"][index]["outcome"], "unknown");
            t.snapshot(&partial(index, true, false));
            let before = fs::read(t.opts.job.join("state.json")).unwrap();
            for action in ["run", "cancel"] {
                let out =
                    tokio::time::timeout(Duration::from_secs(3), command(action).guarded_output())
                        .await
                        .unwrap()
                        .unwrap();
                assert_eq!(out.status.code(), Some(1));
                assert!(
                    String::from_utf8(out.stdout)
                        .unwrap()
                        .contains("already-attempted")
                );
            }
            assert_eq!(fs::read(t.opts.job.join("state.json")).unwrap(), before);
            for p in &t.peers {
                assert!(p.accept().now_or_never().is_none());
            }
        }
    }
}
#[tokio::test]
async fn malformed_and_wrong_ack_then_silence_continues_to_next_peer() {
    for index in 0..3 {
        let t = Trial::new().await;
        let mut execution = t.execution();
        let server = async {
            for p in &t.peers[..index] {
                acknowledge(p, || {}).await;
            }
            let (stream, _) = t.peers[index].accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            for text in [
                "not JSON".to_owned(),
                json!(["OK", "00".repeat(32), true, "wrong"]).to_string(),
            ] {
                ws.send(tokio_tungstenite::tungstenite::Message::Text(text.into()))
                    .await
                    .unwrap();
            }
            while let Some(Ok(frame)) = ws.next().await {
                if frame.is_close() {
                    break;
                }
            }
            for p in &t.peers[index + 1..] {
                acknowledge(p, || {}).await;
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(dispatch_with(&t.opts, &mut execution), server)
        })
        .await
        .unwrap();
        let row = result.unwrap();
        assert_eq!(row["attempts"][index]["outcome"], "unknown");
        for i in 0..3 {
            if i != index {
                assert_eq!(row["attempts"][i]["outcome"], "accepted");
            }
        }
    }
}
#[tokio::test]
async fn cleanup_failure_without_stop_keeps_saved_ack_and_stops_suffix() {
    for index in 0..3 {
        let t = Trial::new().await;
        let mut execution = t.execution();
        execution.checkpoint = Some(Box::new(move |stage| {
            if stage == Stage::PeerCleanup(index) {
                Err("storage-failed")
            } else {
                Ok(())
            }
        }));
        assert_eq!(
            t.run(&mut execution, index + 1).await.unwrap_err(),
            "storage-failed"
        );
        t.snapshot(&partial(index, true, true));
    }
}
#[test]
fn parser_preserves_implicit_port_rejection_with_multi() {
    for url in ["ws://127.0.0.1/", "ws://[::1]/"] {
        let args = [
            "run",
            "--job",
            "job",
            "--allow-id",
            "id",
            "--timeout-ms",
            "300",
            url,
            "ws://127.0.0.1:1234/",
        ];
        assert_eq!(
            options(&args.map(str::to_owned)).err(),
            Some("invalid-policy")
        );
    }
}
#[tokio::test]
async fn parent_identity_replacement_fails_before_and_after_reservation() {
    for index in 0..3 {
        for durable in [false, true] {
            let t = Trial::new().await;
            let mut execution = t.execution();
            let root = t.path.clone();
            let held = root.with_extension("held");
            let previous = held.clone();
            execution.checkpoint = Some(Box::new(move |stage| {
                if stage
                    == if durable {
                        Stage::PeerDurable(index)
                    } else {
                        Stage::PeerSelected(index)
                    }
                {
                    fs::rename(&root, &previous).unwrap();
                    DirBuilder::new().mode(0o700).create(&root).unwrap();
                    DirBuilder::new()
                        .mode(0o700)
                        .create(root.join("job"))
                        .unwrap();
                    fs::copy(previous.join("job/state.json"), root.join("job/state.json")).unwrap();
                }
                Ok(())
            }));
            assert_eq!(
                t.run(&mut execution, index).await.unwrap_err(),
                "storage-failed"
            );
            fs::remove_dir_all(&t.path).unwrap();
            fs::rename(held, &t.path).unwrap();
            t.snapshot(&partial(index, durable, false));
        }
    }
}
#[tokio::test]
async fn terminal_commit_failure_beats_latched_stop_at_both_indices() {
    for index in 0..3 {
        for fault in [
            CommitStage::Write,
            CommitStage::FileSync,
            CommitStage::Rename,
            CommitStage::DirectorySync,
        ] {
            let t = Trial::new().await;
            let mut execution = t.execution();
            let (tx, rx) = tokio::sync::oneshot::channel();
            let mut tx = Some(tx);
            execution.stop = Some(
                async move {
                    let _ = rx.await;
                }
                .boxed()
                .shared(),
            );
            execution.checkpoint = Some(Box::new(move |stage| {
                if stage == Stage::PeerObserved(index, "accepted") {
                    tx.take().unwrap().send(()).unwrap();
                }
                if stage == Stage::PeerCommit(index, true, fault) {
                    Err("storage-failed")
                } else {
                    Ok(())
                }
            }));
            assert_eq!(
                t.run(&mut execution, index + 1).await.unwrap_err(),
                "storage-failed"
            );
            t.snapshot(&partial(index, true, fault == CommitStage::DirectorySync));
        }
    }
}

async fn actual_shutdown_failure(index: usize, latched_stop: bool) {
    let t = Trial::new().await;
    let mut execution = t.execution();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut tx = Some(tx);
    execution.stop = Some(
        async move {
            let _ = rx.await;
        }
        .boxed()
        .shared(),
    );
    let stop = execution.stop.as_ref().unwrap().clone();
    let injected = Rc::new(Cell::new(false));
    let hit = injected.clone();
    execution.publication = Some(Box::new(move |at, publication| {
        if at == index {
            assert!(
                publication.shutdown_ok,
                "real transport cleaned before injected result"
            );
            assert_eq!(
                publication.reports,
                vec![("accepted", Some("exact\\text\u{7f}\u{85}".into()))]
            );
            publication.shutdown_ok = false;
            hit.set(true);
            if latched_stop {
                tx.take().unwrap().send(()).unwrap();
                assert!(
                    crate::publish::stopped(&stop),
                    "shared stop latched before refusal"
                );
            }
        }
    }));
    let selected = Rc::new(std::cell::RefCell::new(Vec::new()));
    let observed = selected.clone();
    execution.checkpoint = Some(Box::new(move |stage| {
        if let Stage::PeerSelected(at) = stage {
            observed.borrow_mut().push(at);
        }
        Ok(())
    }));
    assert_eq!(
        t.run(&mut execution, index + 1).await.unwrap_err(),
        "storage-failed"
    );
    assert!(injected.get(), "missed shutdown failure at {index}");
    assert_eq!(*selected.borrow(), (0..=index).collect::<Vec<_>>());
    t.snapshot(&partial(index, true, true));
    let before = fs::read(t.opts.job.join("state.json")).unwrap();
    super::tests::job_closed().await;
    assert_eq!(dispatch(&t.opts).await.unwrap_err(), "already-attempted");
    assert_eq!(fs::read(t.opts.job.join("state.json")).unwrap(), before);
}
#[tokio::test]
async fn actual_shutdown_failure_first() {
    actual_shutdown_failure(0, false).await;
}
#[tokio::test]
async fn actual_shutdown_failure_second() {
    actual_shutdown_failure(1, false).await;
}
#[tokio::test]
async fn actual_shutdown_failure_first_with_stop() {
    actual_shutdown_failure(0, true).await;
}
#[tokio::test]
async fn actual_shutdown_failure_second_with_stop() {
    actual_shutdown_failure(1, true).await;
}

#[tokio::test]
async fn actual_shutdown_failure_final() {
    actual_shutdown_failure(2, false).await;
}
#[tokio::test]
async fn actual_shutdown_failure_final_with_stop() {
    actual_shutdown_failure(2, true).await;
}

#[tokio::test]
async fn cleanup_owner_cancelled_network_retires_and_refuses_final_success() {
    use futures::{SinkExt, StreamExt};
    for index in [0, 2] {
        let t = Trial::new().await;
        let mut execution = t.execution();
        execution.cleanup_failure_at = Some(index);
        let failed_join = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        execution.cleanup_failed_join = Some(failed_join.clone());
        let peer_work = async {
            for peer in &t.peers[..index] {
                acknowledge(peer, || {}).await;
            }
            let (stream, _) = t.peers[index].accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let event = socket.next().await.unwrap().unwrap();
            let wire: Value = serde_json::from_str(event.to_text().unwrap()).unwrap();
            assert_eq!(wire[0], "EVENT");
            socket
                .send(tokio_tungstenite::tungstenite::Message::Text(
                    json!(["OK", wire[1]["id"], true, "exact\\text\u{7f}\u{85}"])
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            // Cancellation drops the actual network driver. Observe terminal
            // socket state rather than demand a graceful close frame.
            let terminal = tokio::time::timeout(Duration::from_secs(2), socket.next())
                .await
                .unwrap();
            assert!(
                terminal.is_none()
                    || terminal
                        .as_ref()
                        .is_some_and(|m| m.is_err() || m.as_ref().unwrap().is_close())
            );
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(dispatch_with(&t.opts, &mut execution), peer_work)
        })
        .await
        .unwrap();
        assert!(
            failed_join.load(std::sync::atomic::Ordering::SeqCst),
            "real cancelled JoinError observed after retirement"
        );
        assert_eq!(result.err(), Some("storage-failed"));
        t.snapshot(&partial(index, true, true));
        for peer in &t.peers[index + 1..] {
            assert!(
                tokio::time::timeout(Duration::from_millis(10), peer.accept())
                    .await
                    .is_err()
            );
        }
        let bytes = fs::read(t.opts.job.join("state.json")).unwrap();
        super::tests::job_closed().await;
        assert_eq!(dispatch(&t.opts).await.err(), Some("already-attempted"));
        assert_eq!(fs::read(t.opts.job.join("state.json")).unwrap(), bytes);
        let addresses = t
            .peers
            .iter()
            .map(|p| p.local_addr().unwrap())
            .collect::<Vec<_>>();
        crate::process_test::retire(|| {
            drop(t);
            for addr in addresses {
                assert!(
                    std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err()
                );
            }
        })
        .await;
    }
}

async fn terminal_fresh(t: &Trial, mode: &str, expected_exit: i32) -> Value {
    let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--ignored",
        "--exact",
        "schedule::multi_tests::crash_child",
        "--nocapture",
    ])
    .env("G3_TEST_JOB", &t.opts.job)
    .env("G3_TEST_MODE", mode)
    .stdin(std::process::Stdio::null())
    .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(3), cmd.guarded_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out.status.code(), Some(expected_exit));
    assert!(out.stdout.ends_with(b"\n"));
    let text = String::from_utf8(out.stdout).unwrap();
    let mut rows = Vec::new();
    for line in text.lines() {
        if line.starts_with('{') {
            rows.push(serde_json::from_str::<Value>(line).unwrap());
        } else {
            assert!(
                line.is_empty() || line == "running 1 test",
                "unexpected child stdout: {line}"
            );
        }
    }
    assert_eq!(rows.len(), 1, "complete recovery stdout: {text}");
    let row = rows.pop().unwrap();
    assert_eq!(
        out.stderr,
        if mode == "show" {
            Vec::new()
        } else {
            b"applecider-cli: schedule already-attempted\n".to_vec()
        }
    );
    row
}
async fn terminal_no_contact<T>(
    peers: &[std::sync::Arc<TcpListener>],
    work: impl std::future::Future<Output = T>,
) -> T {
    tokio::time::timeout(Duration::from_secs(5),async {tokio::select!{biased;
        _=async { futures::future::select_all(peers.iter().map(|p|Box::pin(p.accept()))).await } , if !peers.is_empty() => panic!("forbidden terminal-save suffix/recovery contact"),
        value=work=>value,
    }}).await.unwrap()
}
async fn terminal_save_case(index: usize, mode: &'static str) {
    let t = Trial::new().await;
    let mut execution = t.execution();
    let clock = Rc::new(Cell::new(60));
    let read_clock = clock.clone();
    execution.clock = Some(Box::new(move || Ok(read_clock.get())));
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut tx = Some(tx);
    let stop = async move {
        let _ = rx.await;
    }
    .boxed()
    .shared();
    execution.stop = Some(stop.clone());
    let reached = Rc::new(Cell::new(0));
    let seen = reached.clone();
    let path = t.opts.job.clone();
    execution.checkpoint = Some(Box::new(move |stage| {
        if stage == Stage::PeerCommit(index, true, CommitStage::DirectorySync) {
            assert_eq!(clock.get(), 60);
            assert!(!crate::publish::stopped(&stop));
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o700
            );
            seen.set(seen.get() + 1);
            match mode {
                "stop" => {
                    tx.take().unwrap().send(()).unwrap();
                    assert!(crate::publish::stopped(&stop));
                }
                "expiry" => clock.set(120),
                "permission" => {
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap()
                }
                "unchanged" => (),
                _ => unreachable!(),
            }
        }
        Ok(())
    }));
    let contacts = if mode == "unchanged" { 3 } else { index + 1 };
    let result = terminal_no_contact(&t.peers[contacts..], async {
        t.run(&mut execution, contacts).await
    })
    .await;
    assert_eq!(reached.get(), 1);
    super::tests::job_closed().await;
    fs::set_permissions(&t.opts.job, fs::Permissions::from_mode(0o700)).unwrap();
    let outcomes = if mode == "unchanged" {
        vec!["accepted"; 3]
    } else {
        partial(index, true, true)
    };
    t.snapshot(&outcomes);
    let fixture: Value = serde_json::from_str(include_str!("../dev/publish.pinned.json")).unwrap();
    let expected = json!({"type":"schedule","action":"show","state":"attempted","id":fixture["fixtures"][0]["id"],"due":60,"expires":120,"relays":t.opts.relays,"event":fixture["fixtures"][0],"attempts":t.opts.relays.iter().zip(&outcomes).map(|(relay,outcome)|json!({"relay":relay,"outcome":outcome,"message":if *outcome=="accepted"{json!("exact\\text\u{7f}\u{85}")}else{Value::Null}})).collect::<Vec<_>>(),"error":null});
    let bytes = fs::read(t.opts.job.join("state.json")).unwrap();
    terminal_no_contact(&t.peers, async {
        assert_eq!(terminal_fresh(&t, "show", 0).await, expected);
        for action in ["run", "cancel"] {
            assert_eq!(
                terminal_fresh(&t, action, 1).await,
                json!({"type":"schedule","action":action,"error":"already-attempted"})
            );
            assert_eq!(fs::read(t.opts.job.join("state.json")).unwrap(), bytes);
        }
    })
    .await;
    for peer in &t.peers {
        assert!(
            tokio::time::timeout(Duration::from_millis(10), peer.accept())
                .await
                .is_err()
        );
    }
    let addresses = t
        .peers
        .iter()
        .map(|p| p.local_addr().unwrap())
        .collect::<Vec<_>>();
    crate::process_test::retire(|| {
        drop(t);
        for address in addresses {
            assert!(
                std::net::TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err()
            );
        }
    })
    .await;
    eprintln!(
        "terminal-save index={index} mode={mode} outcomes={outcomes:?} observed_error={:?}",
        result.as_ref().err()
    );
    if mode == "unchanged" {
        assert!(result.is_ok());
    } else {
        assert_eq!(
            result.err(),
            Some(match mode {
                "stop" => "interrupted",
                "expiry" => "expired",
                "permission" => "invalid-policy",
                _ => unreachable!(),
            }),
            "terminal-save index={index} mode={mode}"
        );
    }
}
#[tokio::test]
async fn terminal_save_transitions_all_indices() {
    for index in 0..3 {
        for mode in ["unchanged", "stop", "expiry", "permission"] {
            terminal_save_case(index, mode).await;
        }
    }
}
