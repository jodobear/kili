use super::*;
use crate::process_test::GuardedSpawn;
use futures::FutureExt;
use std::{cell::Cell, os::unix::fs::PermissionsExt, rc::Rc};
fn fixture() -> Event {
    let value: Value = serde_json::from_str(include_str!("../dev/publish.pinned.json")).unwrap();
    checked_event(value["fixtures"][0].to_string().as_bytes()).unwrap()
}
fn grant() -> Grant {
    Grant {
        key: fixture().pubkey,
        correlation: "a".repeat(64),
        timeout: 500,
    }
}
fn response() -> Vec<u8> {
    format!("{}\n", json!({"type":"sign-response","version":1,"correlation":"a".repeat(64),"status":"signed","event":fixture()})).into_bytes()
}
fn pipes() -> (Pipes, pipe::Receiver, pipe::Sender) {
    let (request_read, request_write) = std::io::pipe().unwrap();
    let (response_read, response_write) = std::io::pipe().unwrap();
    (
        Pipes {
            finish: None,
            request: pipe::Sender::from_owned_fd(request_write.into()).unwrap(),
            response: pipe::Receiver::from_owned_fd(response_read.into()).unwrap(),
        },
        pipe::Receiver::from_owned_fd(request_read.into()).unwrap(),
        pipe::Sender::from_owned_fd(response_write.into()).unwrap(),
    )
}
fn quiet_stop() -> crate::publish::Stop {
    futures::future::pending().boxed().shared()
}
#[tokio::test(start_paused = true)]
async fn adapter_real_deadline_frames_eof_and_ready_tie() {
    for case in [
        "before",
        "tie",
        "partial-open",
        "missing-lf-open",
        "no-eof",
        "missing-lf-eof",
        "empty-eof",
    ] {
        let (mut pipes, mut request, mut reply) = pipes();
        pipes.request.writable().await.unwrap();
        let mut bytes = response();
        if case.starts_with("missing-lf") {
            bytes.pop();
        }
        if case == "partial-open" {
            bytes = b"{".to_vec();
        }
        if case == "empty-eof" {
            bytes.clear();
        }
        let mut partial = false;
        let grant = grant();
        let event = fixture();
        let future = pipes.exchange(b"request\n", &grant, &event, quiet_stop(), &mut partial);
        tokio::pin!(future);
        assert!(future.as_mut().now_or_never().is_none());
        let mut request_bytes = [0; 8];
        pipe_io(request.read_exact(&mut request_bytes))
            .await
            .unwrap();
        assert_eq!(&request_bytes, b"request\n");
        reply.write_all(&bytes).await.unwrap();
        let eof = matches!(case, "before" | "tie" | "missing-lf-eof" | "empty-eof");
        let reply = if eof {
            drop(reply);
            None
        } else {
            Some(reply)
        };
        tokio::time::advance(Duration::from_millis(if case == "before" {
            499
        } else if case == "tie" {
            500
        } else {
            0
        }))
        .await;
        // Poll the real adapter explicitly. Never await a ready boundary and let
        // Tokio auto-advance past the observation.
        let result = if matches!(case, "before" | "tie" | "missing-lf-eof" | "empty-eof") {
            Some(ready_at_current_instant(future.as_mut()).await)
        } else {
            future.as_mut().now_or_never()
        };
        match case {
            "before" => assert_eq!(result.unwrap().unwrap().id, event.id),
            "tie" => assert_eq!(result.unwrap().err(), Some("signer-timeout")),
            "missing-lf-eof" => assert_eq!(result.unwrap().err(), Some("invalid-signer-response")),
            "empty-eof" => assert_eq!(result.unwrap().err(), Some("signer-unavailable")),
            _ => {
                assert!(result.is_none());
                tokio::time::advance(Duration::from_millis(500)).await;
                assert_eq!(
                    ready_at_current_instant(future.as_mut()).await.err(),
                    Some("signer-timeout")
                );
            }
        }
        drop(reply);
    }
}
async fn partial_request_case(stop_ready: bool) {
    let (mut pipes, mut request, _reply) = pipes();
    pipes.request.writable().await.unwrap();
    let mut padding = 0;
    loop {
        match pipes.request.try_write(&[b'p'; 4096]) {
            Ok(n) => padding += n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("{e}"),
        }
    }
    assert!(padding >= 4096);
    let mut freed = [0; 4096];
    pipe_io(request.read_exact(&mut freed)).await.unwrap();
    assert_eq!(freed, [b'p'; 4096]);
    let filler =
        pipe::Sender::from_owned_fd(pipes.request.as_fd().try_clone_to_owned().unwrap()).unwrap();
    let mut intent = originals(&fixture());
    intent["content"] = json!("x".repeat(8192));
    let event = draft(intent.to_string().as_bytes()).unwrap();
    assert!(ClientMessage::Event(event.clone()).to_json().unwrap().len() <= 65536);
    let grant = grant();
    let wire = format!("{}\n", json!({"type":"sign-request","version":1,"correlation":grant.correlation,"mode":"sign-later","id":event.id,"pubkey":event.pubkey,"draft":intent,"due":0,"expires":u64::MAX,"relays":["ws://127.0.0.1:17777/"]})).into_bytes();
    assert!(wire.len() > 4096 && wire.len() <= 131072);
    let mut partial = false;
    let stop_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stop_flag.clone();
    let stop = futures::future::poll_fn(move |_| {
        if stopped.load(std::sync::atomic::Ordering::SeqCst) {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .boxed()
    .shared();
    let mut future = Box::pin(pipes.exchange(&wire, &grant, &event, stop, &mut partial));
    assert!(future.as_mut().now_or_never().is_none());
    tokio::task::yield_now().await;
    assert!(future.as_mut().now_or_never().is_none());
    let mut original_padding = vec![0; padding - 4096];
    pipe_io(request.read_exact(&mut original_padding))
        .await
        .unwrap();
    assert!(original_padding.iter().all(|b| *b == b'p'));
    let mut actual = [0; 1];
    pipe_io(request.read_exact(&mut actual)).await.unwrap();
    assert_eq!(
        actual[0], wire[0],
        "actual production request byte witnessed"
    );
    filler.writable().await.unwrap();
    loop {
        match filler.try_write(&[b'p'; 4096]) {
            Ok(n) => assert!(n > 0),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("{e}"),
        }
    }
    assert!(future.as_mut().now_or_never().is_none());
    tokio::time::advance(Duration::from_millis(499)).await;
    assert!(future.as_mut().now_or_never().is_none());
    if stop_ready {
        stop_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    } else {
        tokio::time::advance(Duration::from_millis(1)).await;
    }
    assert_eq!(
        ready_at_current_instant(future.as_mut()).await.err(),
        Some(if stop_ready {
            "interrupted"
        } else {
            "signer-timeout"
        })
    );
    drop(future);
    assert!(
        partial,
        "deadline expired while real legal request remained incomplete"
    );
}
#[tokio::test(start_paused = true)]
async fn adapter_partial_request_same_deadline_with_real_backpressure() {
    partial_request_case(false).await;
}
#[tokio::test(start_paused = true)]
async fn adapter_stop_during_partial_blocked_request() {
    partial_request_case(true).await;
}

struct Trial {
    scratch: super::super::tests::Scratch,
    opts: Options,
    peer: tokio::net::TcpListener,
}
impl Trial {
    async fn new() -> Self {
        let scratch = super::super::tests::Scratch::new();
        let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", peer.local_addr().unwrap());
        let opts = options(
            &[
                "create",
                "--mode",
                "sign-later",
                "--job",
                scratch.0.join("job").to_str().unwrap(),
                "--due",
                "60",
                "--expires",
                "120",
                &url,
            ]
            .map(str::to_owned),
        )
        .unwrap();
        let event = draft(&originals(&fixture()).to_string().into_bytes()).unwrap();
        store(&opts, Some(event)).unwrap();
        let opts = options(
            &[
                "run",
                "--mode",
                "sign-later",
                "--job",
                scratch.0.join("job").to_str().unwrap(),
                "--allow-id",
                &fixture().id,
                "--allow-pubkey",
                &fixture().pubkey,
                "--correlation",
                &"a".repeat(64),
                "--signer-stdio",
                "--signer-timeout-ms",
                "500",
                "--timeout-ms",
                "200",
                &url,
            ]
            .map(str::to_owned),
        )
        .unwrap();
        Self {
            scratch,
            opts,
            peer,
        }
    }
    fn snapshot(&self, state: &str, signer: &str) {
        let job = Job::read(&self.opts.job).unwrap();
        assert_eq!(job.state, state);
        assert_eq!(job.deferred.as_ref().unwrap().signer, signer);
        assert!(job.attempts.is_none());
        assert!(job.row("show")["event"].is_null());
    }
}
#[tokio::test]
async fn owner_claim_sync_failures_never_request_or_reserve() {
    for fault in [
        CommitStage::Write,
        CommitStage::FileSync,
        CommitStage::Rename,
        CommitStage::DirectorySync,
    ] {
        let trial = Trial::new().await;
        lifecycle_guard(&trial.peer, async {
            let (pipes, mut request, _reply) = pipes();
            let mut execution = Execution {
                signer_pipes: Some(pipes),
                clock: Some(Box::new(|| Ok(60))),
                checkpoint: Some(Box::new(move |stage| {
                    if stage == Stage::SignClaimCommit(fault) {
                        Err("storage-failed")
                    } else {
                        Ok(())
                    }
                })),
                ..Default::default()
            };
            assert_eq!(
                dispatch_with(&trial.opts, &mut execution).await.err(),
                Some("storage-failed")
            );
            let mut bytes = Vec::new();
            drain_pipe(&mut request, &mut bytes).await.unwrap();
            assert!(bytes.is_empty());
            if fault == CommitStage::DirectorySync {
                trial.snapshot("consumed", "unknown");
            } else {
                trial.snapshot("scheduled", "unrequested");
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(10), trial.peer.accept())
                    .await
                    .is_err()
            );
            fault_recovery(&trial).await;
        })
        .await;
        retire_trial(trial).await;
    }
}
#[tokio::test]
async fn owner_post_claim_sync_window_permission_identity_matrix() {
    for case in [
        "stop",
        "backward",
        "expiry",
        "clock-error",
        "parent-permission",
        "job-permission",
        "state-permission",
        "parent-identity",
        "job-identity",
        "state-identity",
        "intent",
        "grant-key",
        "grant-id",
        "grant-relay",
    ] {
        let trial = Trial::new().await;
        lifecycle_guard(&trial.peer, async {
            let time = Rc::new(Cell::new(Ok(60)));
            let stop_cell = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stop_reader = stop_cell.clone();
            let stop = futures::future::poll_fn(move |_| {
                if stop_reader.load(std::sync::atomic::Ordering::SeqCst) {
                    std::task::Poll::Ready(())
                } else {
                    std::task::Poll::Pending
                }
            })
            .boxed()
            .shared();
            let path = trial.opts.job.clone();
            let root = trial.scratch.0.clone();
            let change_time = time.clone();
            let expected = match case {
                "stop" => "interrupted",
                "backward" => "not-due",
                "expiry" => "expired",
                "parent-permission" | "job-permission" => "invalid-policy",
                "state-permission" | "intent" => "invalid-job",
                "grant-key" | "grant-id" | "grant-relay" => "permission-denied",
                _ => "storage-failed",
            };
            let (pipes, mut request, _reply) = pipes();
            let mut execution = Execution {
                post_claim_options: if case.starts_with("grant-") {
                    Some(Box::new(move |opts| match case {
                        "grant-key" => opts.signer.as_mut().unwrap().key = "0".repeat(64),
                        "grant-id" => opts.allow_id = Some("0".repeat(64)),
                        "grant-relay" => opts.relays = vec!["ws://127.0.0.1:1/".into()],
                        _ => unreachable!(),
                    }))
                } else {
                    None
                },
                signer_pipes: Some(pipes),
                stop: Some(stop),
                clock: Some(Box::new(move || time.get())),
                checkpoint: Some(Box::new(move |stage| {
                    if stage == Stage::SignClaimDurable {
                        match case {
                            "stop" => stop_cell.store(true, std::sync::atomic::Ordering::SeqCst),
                            "backward" => change_time.set(Ok(59)),
                            "expiry" => change_time.set(Ok(120)),
                            "clock-error" => change_time.set(Err("storage-failed")),
                            "parent-permission" => {
                                fs::set_permissions(&root, fs::Permissions::from_mode(0o755))
                                    .unwrap()
                            }
                            "job-permission" => {
                                fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
                                    .unwrap()
                            }
                            "state-permission" => fs::set_permissions(
                                path.join("state.json"),
                                fs::Permissions::from_mode(0o644),
                            )
                            .unwrap(),
                            "parent-identity" => {
                                fs::rename(&root, root.with_extension("held")).unwrap();
                                DirBuilder::new().mode(0o700).create(&root).unwrap();
                            }
                            "job-identity" => {
                                fs::rename(&path, path.with_extension("held")).unwrap();
                                DirBuilder::new().mode(0o700).create(&path).unwrap();
                            }
                            "state-identity" => {
                                let bytes = fs::read(path.join("state.json")).unwrap();
                                fs::rename(path.join("state.json"), path.join("held-state"))
                                    .unwrap();
                                fs::write(path.join("state.json"), bytes).unwrap();
                                fs::set_permissions(
                                    path.join("state.json"),
                                    fs::Permissions::from_mode(0o600),
                                )
                                .unwrap();
                            }
                            "intent" => {
                                let mut job = Job::read(&path).unwrap();
                                job.due = 61;
                                commit(&path, &private_dir(&path).unwrap(), &job).unwrap();
                            }
                            "grant-key" | "grant-id" | "grant-relay" => (),
                            _ => unreachable!(),
                        }
                    }
                    Ok(())
                })),
                ..Default::default()
            };
            let result = dispatch_with(&trial.opts, &mut execution).await;
            let mut bytes = Vec::new();
            drain_pipe(&mut request, &mut bytes).await.unwrap();
            assert!(
                bytes.is_empty(),
                "no actual request byte after {case}, observed {} bytes: {}",
                bytes.len(),
                String::from_utf8_lossy(&bytes)
            );
            assert_eq!(result.err(), Some(expected), "{case}");
            assert!(
                tokio::time::timeout(Duration::from_millis(10), trial.peer.accept())
                    .await
                    .is_err()
            );
            match case {
                "parent-identity" => {
                    fs::remove_dir(&trial.scratch.0).unwrap();
                    fs::rename(trial.scratch.0.with_extension("held"), &trial.scratch.0).unwrap();
                }
                "job-identity" => {
                    fs::remove_dir(&trial.opts.job).unwrap();
                    fs::rename(trial.opts.job.with_extension("held"), &trial.opts.job).unwrap();
                }
                _ => (),
            }
            for path in [&trial.scratch.0, &trial.opts.job] {
                fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            fs::set_permissions(
                trial.opts.job.join("state.json"),
                fs::Permissions::from_mode(0o600),
            )
            .unwrap();
            trial.snapshot("consumed", "unknown");
            let show = fresh(&trial.opts.job, "show").await;
            assert_eq!(show["state"], "consumed");
            assert_eq!(show["signer"], "unknown");
            assert_eq!(show["event"], Value::Null);
            assert_eq!(show["attempts"], json!([]));
            assert_eq!(show["signer_error"], Value::Null);
            for action in ["run", "cancel"] {
                assert_eq!(
                    fresh(&trial.opts.job, action).await["error"],
                    "already-consumed"
                );
            }
            assert_eq!(
                dispatch_with(&trial.opts, &mut Execution::default())
                    .await
                    .err(),
                Some("already-consumed")
            );
        })
        .await;
        retire_trial(trial).await;
    }
}
async fn host_reply(
    mut request: pipe::Receiver,
    mut reply: pipe::Sender,
    peer: &tokio::net::TcpListener,
) {
    let mut bytes = Vec::new();
    loop {
        let mut byte = [0];
        tokio::select! {
            _ = peer.accept() => panic!("relay contact before signed reply"),
            n = pipe_io(request.read(&mut byte)) => { assert_eq!(n.unwrap(),1); bytes.push(byte[0]); },
        }
        if bytes.ends_with(b"\n") {
            break;
        }
    }
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["type"], "sign-request");
    assert_eq!(value["id"], fixture().id);
    assert_eq!(value["draft"], originals(&fixture()));
    assert_eq!(value["due"], 60);
    assert_eq!(value["expires"], 120);
    reply.write_all(&response()).await.unwrap();
    drop(reply);
    let mut remaining = Vec::new();
    drain_pipe(&mut request, &mut remaining).await.unwrap();
    assert!(remaining.is_empty(), "exactly one request");
}
async fn accepted(peer: &tokio::net::TcpListener) {
    use futures::{SinkExt, StreamExt};
    let (stream, _) = peer.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let message = socket.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap(),
        json!(["EVENT", fixture()])
    );
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            json!(["OK", fixture().id, true, "fixture replay"])
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    while let Some(message) = socket.next().await {
        if message.unwrap().is_close() {
            break;
        }
    }
}
#[tokio::test]
async fn owner_signed_save_faults_precede_every_reservation() {
    for fault in [
        CommitStage::Write,
        CommitStage::FileSync,
        CommitStage::Rename,
        CommitStage::DirectorySync,
    ] {
        let trial = Trial::new().await;
        lifecycle_guard(&trial.peer, async {
        let (pipes, request, reply) = pipes();
        let mut execution = Execution {
            signer_pipes: Some(pipes),
            clock: Some(Box::new(|| Ok(60))),
            checkpoint: Some(Box::new(move |stage| {
                if stage == Stage::SignSaveCommit(fault) {
                    Err("storage-failed")
                } else {
                    Ok(())
                }
            })),
            ..Default::default()
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::select! {
                _ = trial.peer.accept() => panic!("forbidden relay contact before durable signed result"),
                result = async { tokio::join!(dispatch_with(&trial.opts, &mut execution), host_reply(request, reply, &trial.peer)) } => result,
            }
        })
        .await
        .unwrap();
        assert_eq!(result.err(), Some("storage-failed"));
        let job = Job::read(&trial.opts.job).unwrap();
        assert_eq!(job.state, "consumed");
        assert!(job.attempts.is_none());
        assert_eq!(
            job.deferred.as_ref().unwrap().signer,
            if fault == CommitStage::DirectorySync {
                "signed"
            } else {
                "unknown"
            }
        );
        assert_eq!(
            dispatch_with(&trial.opts, &mut Execution::default())
                .await
                .err(),
            Some("already-consumed")
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(10), trial.peer.accept())
                .await
                .is_err()
        );
        fault_recovery(&trial).await;
        }).await;
        retire_trial(trial).await;
    }
}
#[tokio::test]
async fn owner_after_reply_and_signed_sync_wall_stop_permission_matrix() {
    for barrier in [Stage::SignResponse, Stage::SignSaved] {
        for case in [
            "due",
            "last-valid",
            "backward",
            "expiry",
            "clock-error",
            "stop",
            "permission",
        ] {
            let trial = Trial::new().await;
            let case_work = async {
                let (pipes, request, reply) = pipes();
                let time = Rc::new(Cell::new(Ok(60)));
                let change_time = time.clone();
                let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let stop_reader = stop.clone();
                let stop_signal = futures::future::poll_fn(move |_| {
                    if stop_reader.load(std::sync::atomic::Ordering::SeqCst) {
                        std::task::Poll::Ready(())
                    } else {
                        std::task::Poll::Pending
                    }
                })
                .boxed()
                .shared();
                let path = trial.opts.job.clone();
                let mut execution = Execution {
                    signer_pipes: Some(pipes),
                    stop: Some(stop_signal),
                    clock: Some(Box::new(move || time.get())),
                    checkpoint: Some(Box::new(move |stage| {
                        if stage == barrier {
                            match case {
                                "due" => change_time.set(Ok(60)),
                                "last-valid" => change_time.set(Ok(119)),
                                "backward" => change_time.set(Ok(59)),
                                "expiry" => change_time.set(Ok(120)),
                                "clock-error" => change_time.set(Err("storage-failed")),
                                "stop" => stop.store(true, std::sync::atomic::Ordering::SeqCst),
                                "permission" => {
                                    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
                                        .unwrap()
                                }
                                _ => unreachable!(),
                            }
                        }
                        Ok(())
                    })),
                    ..Default::default()
                };
                let positive = matches!(case, "due" | "last-valid");
                let server = async {
                    host_reply(request, reply, &trial.peer).await;
                    if positive {
                        accepted(&trial.peer).await;
                    }
                };
                let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
                    tokio::join!(dispatch_with(&trial.opts, &mut execution), server)
                })
                .await
                .unwrap();
                fs::set_permissions(&trial.opts.job, fs::Permissions::from_mode(0o700)).unwrap();
                let job = Job::read(&trial.opts.job).unwrap();
                if positive {
                    assert_eq!(result.unwrap()["attempts"][0]["outcome"], "accepted");
                    assert_eq!(job.state, "attempted");
                    assert_eq!(job.row("show")["event"], json!(fixture()));
                } else {
                    assert_eq!(
                        result.err(),
                        Some(match case {
                            "backward" => "not-due",
                            "expiry" => "expired",
                            "stop" => "interrupted",
                            "permission" => "invalid-policy",
                            _ => "storage-failed",
                        })
                    );
                    assert_eq!(job.state, "consumed");
                    assert!(job.attempts.is_none());
                    assert_eq!(
                        job.deferred.as_ref().unwrap().signer,
                        if barrier == Stage::SignSaved {
                            "signed"
                        } else {
                            "unknown"
                        }
                    );
                    assert!(
                        tokio::time::timeout(Duration::from_millis(10), trial.peer.accept())
                            .await
                            .is_err()
                    );
                }
                assert_eq!(
                    dispatch_with(&trial.opts, &mut Execution::default())
                        .await
                        .err(),
                    Some("already-consumed")
                );
                let snapshot = Job::read(&trial.opts.job).unwrap().row("show");
                let bytes = fs::read(trial.opts.job.join("state.json")).unwrap();
                lifecycle_guard(&trial.peer, async {
                    assert_eq!(fresh(&trial.opts.job, "show").await, snapshot);
                    for action in ["run", "cancel"] {
                        assert_eq!(
                            fresh(&trial.opts.job, action).await,
                            json!({"type":"schedule","action":action,"error":"already-consumed"})
                        );
                        assert_eq!(fs::read(trial.opts.job.join("state.json")).unwrap(), bytes);
                    }
                })
                .await;
            };
            if matches!(case, "due" | "last-valid") {
                tokio::time::timeout(Duration::from_secs(5), case_work)
                    .await
                    .unwrap();
            } else {
                lifecycle_guard(&trial.peer, case_work).await;
            }
            retire_trial(trial).await;
        }
    }
}
#[test]
#[ignore = "owned G4 crash and initial-lock child only"]
fn process_child() {
    let job_path = PathBuf::from(std::env::var_os("G4_TEST_JOB").unwrap());
    let mode = std::env::var("G4_TEST_MODE").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let job = Job::read(&job_path).unwrap();
    let mut args = vec![
        "run".into(),
        "--mode".into(),
        "sign-later".into(),
        "--job".into(),
        job_path.to_str().unwrap().into(),
        "--allow-id".into(),
        job.event.id.clone(),
        "--allow-pubkey".into(),
        job.event.pubkey.clone(),
        "--correlation".into(),
        std::env::var("G4_TEST_CORRELATION").unwrap_or_else(|_| "a".repeat(64)),
        "--signer-stdio".into(),
        "--signer-timeout-ms".into(),
        "5000".into(),
        "--timeout-ms".into(),
        "200".into(),
    ];
    args.extend(job.relays.clone());
    if mode == "deny-run" {
        let at = args.iter().position(|a| a == "--allow-id").unwrap();
        args[at + 1] = "0".repeat(64);
        std::process::exit(runtime.block_on(execute(args)));
    }
    if mode == "cancel-scheduled" {
        std::process::exit(runtime.block_on(execute(vec![
            "cancel".into(),
            "--job".into(),
            job_path.to_str().unwrap().into(),
        ])));
    }
    if matches!(mode.as_str(), "show" | "cancel" | "run") {
        if mode != "run" {
            args = vec![mode, "--job".into(), job_path.to_str().unwrap().into()];
        }
        std::process::exit(runtime.block_on(execute(args)));
    }
    let opts = options(&args).unwrap();
    let clock_path = job_path.parent().unwrap().join("controlled-clock");
    let mut execution = Execution {
        clock: Some(Box::new(move || {
            if clock_path.exists() {
                fs::read_to_string(&clock_path)
                    .map_err(|_| "storage-failed")?
                    .parse()
                    .map_err(|_| "storage-failed")
            } else {
                Ok(60)
            }
        })),
        checkpoint: Some(Box::new(move |stage| {
            let gate = match mode.as_str() {
                "claim" => Stage::SignClaimDurable,
                "reply" => Stage::SignResponse,
                "signed" => Stage::SignSaved,
                "reserved" => Stage::PeerDurable(0),
                "ack" => Stage::PeerObserved(0, "accepted"),
                "race" => Stage::BeforeLock,
                _ => panic!("unknown child mode"),
            };
            if stage == gate {
                eprintln!("G4_BARRIER");
                std::io::stderr().flush().unwrap();
                if mode != "race" {
                    loop {
                        std::thread::park();
                    }
                }
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).unwrap();
                assert_eq!(line, "go\n");
            }
            Ok(())
        })),
        ..Default::default()
    };
    let result = runtime.block_on(dispatch_with(&opts, &mut execution));
    match result {
        Ok(row) => {
            println!("{row}");
            std::process::exit(0);
        }
        Err(error) => {
            println!(
                "{}",
                json!({"type":"schedule","action":"run","error":error})
            );
            std::process::exit(1);
        }
    }
}
fn child(path: &Path, mode: &str) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--ignored",
        "--exact",
        "schedule::deferred::tests::process_child",
        "--nocapture",
    ])
    .env("G4_TEST_JOB", path)
    .env("G4_TEST_MODE", mode)
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);
    cmd
}
async fn barrier(stderr: &mut tokio::io::BufReader<tokio::process::ChildStderr>) {
    use tokio::io::AsyncBufReadExt;
    loop {
        let mut line = String::new();
        assert!(pipe_io(stderr.read_line(&mut line)).await.unwrap() > 0);
        if line == "G4_BARRIER\n" {
            break;
        }
    }
}
async fn json_line(stdout: &mut tokio::io::BufReader<tokio::process::ChildStdout>) -> Value {
    use tokio::io::AsyncBufReadExt;
    loop {
        let mut line = String::new();
        assert!(pipe_io(stdout.read_line(&mut line)).await.unwrap() > 0);
        if line.starts_with('{') {
            return serde_json::from_str(&line).unwrap();
        }
    }
}
async fn fresh(path: &Path, mode: &str) -> Value {
    fresh_status(path, mode, if mode == "show" { 0 } else { 1 }).await
}
async fn fresh_status(path: &Path, mode: &str, expected_exit: i32) -> Value {
    let mut process = child(path, mode).guarded_spawn().unwrap();
    drop(process.stdin.take());
    let out = tokio::time::timeout(Duration::from_secs(3), process.wait_with_output())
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
                "unexpected recovery stdout: {line}"
            );
        }
    }
    assert_eq!(rows.len(), 1, "full recovery stdout: {text}");
    let row = rows.pop().unwrap();
    let diagnostic = if let Some(code) = row["error"].as_str() {
        format!("applecider-cli: schedule {code}\n")
    } else {
        String::new()
    };
    assert_eq!(out.stderr, diagnostic.as_bytes());
    row
}
async fn lifecycle_guard<T>(
    peer: &tokio::net::TcpListener,
    work: impl std::future::Future<Output = T>,
) -> T {
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {biased;
            _=peer.accept()=>panic!("forbidden contact during owner/recovery lifecycle"),
            result=work=>result,
        }
    })
    .await
    .unwrap()
}
async fn retire_trial(trial: Trial) {
    assert!(
        tokio::time::timeout(Duration::from_millis(10), trial.peer.accept())
            .await
            .is_err(),
        "queued late contact"
    );
    let addr = trial.peer.local_addr().unwrap();
    crate::process_test::retire(|| {
        drop(trial);
        assert!(
            std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err(),
            "listener survived teardown"
        );
    });
}
async fn fault_recovery(trial: &Trial) {
    let expected = Job::read(&trial.opts.job).unwrap();
    let bytes = fs::read(trial.opts.job.join("state.json")).unwrap();
    assert_eq!(fresh(&trial.opts.job, "show").await, expected.row("show"));
    if expected.state == "scheduled" {
        assert_eq!(eligible(&trial.opts, &expected, 60), Ok(()));
        assert_eq!(
            fresh_status(&trial.opts.job, "deny-run", 2).await,
            json!({"type":"schedule","action":"run","error":"permission-denied"})
        );
        assert_eq!(fs::read(trial.opts.job.join("state.json")).unwrap(), bytes);
        let cancelled = fresh_status(&trial.opts.job, "cancel-scheduled", 0).await;
        assert_eq!(cancelled["state"], "cancelled");
        let shown = fresh(&trial.opts.job, "show").await;
        assert_eq!(shown["signer"], "unrequested");
        assert_eq!(shown["event"], Value::Null);
        assert_eq!(shown["attempts"], json!([]));
    } else {
        for action in ["run", "cancel"] {
            assert_eq!(
                fresh(&trial.opts.job, action).await,
                json!({"type":"schedule","action":action,"error":"already-consumed"})
            );
            assert_eq!(fs::read(trial.opts.job.join("state.json")).unwrap(), bytes);
        }
    }
}

#[tokio::test]
async fn owner_actual_sigkill_claim_reply_signed_recovery_no_repeat() {
    for mode in ["claim", "reply", "signed", "reserved", "ack"] {
        let trial = Trial::new().await;
        let case_work = async {
            let mut process = child(&trial.opts.job, mode).guarded_spawn().unwrap();
            let pid = process.id().unwrap();
            let mut stderr = tokio::io::BufReader::new(process.stderr.take().unwrap());
            let mut stdout = tokio::io::BufReader::new(process.stdout.take().unwrap());
            if mode != "claim" {
                let input = lifecycle_guard(&trial.peer, async {
                    let request = json_line(&mut stdout).await;
                    assert_eq!(request["type"], "sign-request");
                    let mut input = process.stdin.take().unwrap();
                    input.write_all(&response()).await.unwrap();
                    input
                })
                .await;
                drop(input);
            }
            let mut observed_socket = if mode == "ack" {
                use futures::{SinkExt, StreamExt};
                let (stream, _) = trial.peer.accept().await.unwrap();
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                let message = socket.next().await.unwrap().unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap(),
                    json!(["EVENT", fixture()])
                );
                socket
                    .send(tokio_tungstenite::tungstenite::Message::Text(
                        json!(["OK", fixture().id, true, "fixture replay"])
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                Some(socket)
            } else {
                None
            };
            tokio::time::timeout(Duration::from_secs(3), barrier(&mut stderr))
                .await
                .unwrap();
            assert!(
                tokio::process::Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .guarded_status()
                    .await
                    .unwrap()
                    .success()
            );
            let status = tokio::time::timeout(Duration::from_secs(3), process.wait())
                .await
                .unwrap()
                .unwrap();
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(9));
            let mut tail = Vec::new();
            drain_pipe(&mut stdout, &mut tail).await.unwrap();
            if mode == "claim" {
                for line in String::from_utf8(tail).unwrap().lines() {
                    assert!(line.is_empty() || line == "running 1 test");
                }
            } else {
                assert!(tail.is_empty(), "extra kill-phase stdout");
            }
            let mut diagnostics = Vec::new();
            drain_pipe(&mut stderr, &mut diagnostics).await.unwrap();
            assert!(
                diagnostics.is_empty(),
                "extra kill-phase stderr after barrier"
            );
            lifecycle_guard(&trial.peer,async {
        let before=fs::read(trial.opts.job.join("state.json")).unwrap();
        let row = fresh(&trial.opts.job, "show").await;
        let attempted = matches!(mode, "reserved" | "ack");
        let signed = matches!(mode, "signed" | "reserved" | "ack");
        assert_eq!(
            row["state"],
            if attempted { "attempted" } else { "consumed" }
        );
        assert_eq!(
            row["attempts"],
            if attempted {
                json!([{"relay": trial.opts.relays[0], "outcome":"unknown", "message":null}])
            } else {
                json!([])
            }
        );
        assert_eq!(row["signer"], if signed { "signed" } else { "unknown" });
        assert_eq!(
            row["event"],
            if signed {
                json!(fixture())
            } else {
                Value::Null
            }
        );
        drop(observed_socket.take());
        for action in ["run", "cancel"] {
            assert_eq!(
                fresh(&trial.opts.job, action).await["error"],
                "already-consumed"
            );
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(10), trial.peer.accept())
                .await
                .is_err()
        );
        assert_eq!(fs::read(trial.opts.job.join("state.json")).unwrap(),before);
        eprintln!("owned G4 kill mode={mode} signal=9 state={} signer={} attempts={}",row["state"],row["signer"],row["attempts"]);
        }).await;
        };
        if mode == "ack" {
            tokio::time::timeout(Duration::from_secs(6), case_work)
                .await
                .unwrap();
        } else {
            lifecycle_guard(&trial.peer, case_work).await;
        }
        retire_trial(trial).await;
    }
}
#[tokio::test]
async fn owner_simultaneous_initial_executors_one_prompt_and_nonblocking_loser() {
    for (reverse, expire) in [(false, false), (true, false), (false, true), (true, true)] {
        let trial = Trial::new().await;
        let mut a = child(&trial.opts.job, "race").guarded_spawn().unwrap();
        let mut b = child(&trial.opts.job, "race")
            .env("G4_TEST_CORRELATION", "b".repeat(64))
            .guarded_spawn()
            .unwrap();
        let mut ae = tokio::io::BufReader::new(a.stderr.take().unwrap());
        let mut be = tokio::io::BufReader::new(b.stderr.take().unwrap());
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(barrier(&mut ae), barrier(&mut be));
        })
        .await
        .unwrap();
        if reverse {
            b.stdin.as_mut().unwrap().write_all(b"go\n").await.unwrap();
            a.stdin.as_mut().unwrap().write_all(b"go\n").await.unwrap();
        } else {
            a.stdin.as_mut().unwrap().write_all(b"go\n").await.unwrap();
            b.stdin.as_mut().unwrap().write_all(b"go\n").await.unwrap();
        }
        let mut ao = tokio::io::BufReader::new(a.stdout.take().unwrap());
        let mut bo = tokio::io::BufReader::new(b.stdout.take().unwrap());
        let (ar, br) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(json_line(&mut ao), json_line(&mut bo))
        })
        .await
        .unwrap();
        assert_eq!(
            [&ar, &br]
                .iter()
                .filter(|r| r["type"] == "sign-request")
                .count(),
            1
        );
        let (winner, loser) = if ar["type"] == "sign-request" {
            (&mut a, &mut b)
        } else {
            (&mut b, &mut a)
        };
        let winner_token = if ar["type"] == "sign-request" {
            ar["correlation"].clone()
        } else {
            br["correlation"].clone()
        };
        let loser_row = if ar["type"] == "sign-request" { br } else { ar };
        assert_eq!(loser_row["error"], "storage-failed");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), loser.wait())
                .await
                .unwrap()
                .unwrap()
                .code(),
            Some(1)
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(10), trial.peer.accept())
                .await
                .is_err()
        );
        if expire {
            fs::write(trial.scratch.0.join("controlled-clock"), "120").unwrap();
        }
        let mut input = winner.stdin.take().unwrap();
        input.write_all(format!("{}\n", json!({"type":"sign-response","version":1,"correlation":winner_token,"status":"signed","event":fixture()})).as_bytes()).await.unwrap();
        drop(input);
        if expire {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), winner.wait())
                    .await
                    .unwrap()
                    .unwrap()
                    .code(),
                Some(1)
            );
            let row = lifecycle_guard(&trial.peer, fresh(&trial.opts.job, "show")).await;
            assert_eq!(row["state"], "consumed");
            assert_eq!(row["signer"], "unknown");
            assert_eq!(row["attempts"], json!([]));
            assert!(
                tokio::time::timeout(Duration::from_millis(10), trial.peer.accept())
                    .await
                    .is_err()
            );
        } else {
            let ((), status) = tokio::time::timeout(Duration::from_secs(4), async {
                tokio::join!(accepted(&trial.peer), winner.wait())
            })
            .await
            .unwrap();
            assert_eq!(status.unwrap().code(), Some(0));
            assert_eq!(
                lifecycle_guard(&trial.peer, fresh(&trial.opts.job, "show")).await["attempts"][0]["outcome"],
                "accepted"
            );
        }
        assert_eq!(
            lifecycle_guard(&trial.peer, fresh(&trial.opts.job, "run")).await["error"],
            "already-consumed"
        );
        lifecycle_guard(&trial.peer,async {
            let mut a_tail=Vec::new();let mut b_tail=Vec::new();drain_pipe(&mut ao,&mut a_tail).await.unwrap();drain_pipe(&mut bo,&mut b_tail).await.unwrap();
            let (winner_tail,loser_tail)=if loser_row==json!({"type":"schedule","action":"run","error":"storage-failed"}) && winner_token==json!("a".repeat(64)) {(&a_tail,&b_tail)}else{(&b_tail,&a_tail)};
            assert!(loser_tail.is_empty(),"extra loser stdout");
            assert!(winner_tail.ends_with(b"\n"));let terminal:Value=serde_json::from_slice(winner_tail).unwrap();
            if expire {assert_eq!(terminal,json!({"type":"schedule","action":"run","error":"expired"}));}
            else {assert_eq!(terminal,json!({"type":"schedule","action":"run","mode":"sign-later","state":"attempted","id":fixture().id,"attempts":[{"relay":trial.opts.relays[0],"outcome":"accepted","message":"fixture replay"}],"error":null}));}
            let bytes=fs::read(trial.opts.job.join("state.json")).unwrap();let expected=Job::read(&trial.opts.job).unwrap().row("show");assert_eq!(fresh(&trial.opts.job,"show").await,expected);
            for action in ["run","cancel"] {assert_eq!(fresh(&trial.opts.job,action).await["error"],"already-consumed");assert_eq!(fs::read(trial.opts.job.join("state.json")).unwrap(),bytes);}
        }).await;
        retire_trial(trial).await;
    }
}

#[test]
fn draft_actual_input_and_sdk_event_bounds_preserve_values() {
    let original = originals(&fixture());
    let mut bytes = original.to_string().into_bytes();
    bytes.resize(65536, b' ');
    assert_eq!(draft(&bytes).unwrap().id, fixture().id);
    bytes.push(b' ');
    assert_eq!(draft(&bytes).err(), Some("too-large"));
    let mut value = original.clone();
    value["content"] = json!("");
    let empty = draft(value.to_string().as_bytes()).unwrap();
    let overhead = ClientMessage::Event(empty).to_json().unwrap().len();
    value["content"] = json!("x".repeat(65536 - overhead));
    let exact = draft(value.to_string().as_bytes()).unwrap();
    assert_eq!(ClientMessage::Event(exact).to_json().unwrap().len(), 65536);
    value["content"].as_str().unwrap();
    value["content"] = json!(format!("{}x", value["content"].as_str().unwrap()));
    assert_eq!(draft(value.to_string().as_bytes()).err(), Some("too-large"));
    for content in ["quote\"backslash\\control\u{0}newline\n", "日本語🦀"] {
        value["content"] = json!(content);
        assert_eq!(
            originals(&draft(value.to_string().as_bytes()).unwrap()),
            value
        );
    }
}

#[tokio::test(start_paused = true)]
async fn adapter_invalid_complete_frame_terminal_before_eof() {
    for bytes in [b"{invalid".to_vec(),format!("{}\n",json!({"type":"sign-response","version":1,"correlation":"b".repeat(64),"status":"signed","event":fixture()})).into_bytes()] {
        let (mut pipes,mut request,mut reply)=pipes();pipes.request.writable().await.unwrap();
        let grant=grant();let event=fixture();let mut partial=false;
        let future=pipes.exchange(b"request\n",&grant,&event,quiet_stop(),&mut partial);tokio::pin!(future);
        assert!(future.as_mut().now_or_never().is_none());
        let mut buf=[0;8];pipe_io(request.read_exact(&mut buf)).await.unwrap();reply.write_all(&bytes).await.unwrap();
        assert_eq!(ready_at_current_instant(future.as_mut()).await.err(),Some("invalid-signer-response"));
    }
}

#[tokio::test]
async fn owner_positive_observes_signed_snapshot_before_first_reservation() {
    let trial = Trial::new().await;
    let (pipes, request, reply) = pipes();
    let observed = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = observed.clone();
    let path = trial.opts.job.clone();
    let mut execution = Execution {
        signer_pipes: Some(pipes),
        clock: Some(Box::new(|| Ok(60))),
        checkpoint: Some(Box::new(move |stage| {
            if matches!(
                stage,
                Stage::SignClaimDurable
                    | Stage::SignResponse
                    | Stage::SignSaved
                    | Stage::PeerSelected(0)
                    | Stage::PeerDurable(0)
            ) {
                let stored = Job::read(&path).unwrap();
                if matches!(stage, Stage::SignClaimDurable | Stage::SignResponse) {
                    assert_eq!(stored.deferred.as_ref().unwrap().signer, "unknown");
                    assert!(stored.attempts.is_none());
                } else {
                    assert_eq!(stored.row("show")["event"], json!(fixture()));
                    assert_eq!(stored.deferred.as_ref().unwrap().signer, "signed");
                    assert_eq!(stored.attempts.is_some(), stage == Stage::PeerDurable(0));
                }
                seen.borrow_mut().push(stage);
            }
            Ok(())
        })),
        ..Default::default()
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(dispatch_with(&trial.opts, &mut execution), async {
            host_reply(request, reply, &trial.peer).await;
            accepted(&trial.peer).await;
        })
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap()["attempts"][0]["outcome"], "accepted");
    assert_eq!(
        *observed.borrow(),
        vec![
            Stage::SignClaimDurable,
            Stage::SignResponse,
            Stage::SignSaved,
            Stage::PeerSelected(0),
            Stage::PeerDurable(0)
        ]
    );
    lifecycle_guard(&trial.peer, async {
        assert_eq!(
            fresh(&trial.opts.job, "show").await["event"],
            json!(fixture())
        );
        for action in ["run", "cancel"] {
            assert_eq!(
                fresh(&trial.opts.job, action).await["error"],
                "already-consumed"
            );
        }
    })
    .await;
    retire_trial(trial).await;
}

#[tokio::test]
async fn stored_deferred_duplicate_member_never_silently_collapses() {
    let trial = Trial::new().await;
    let path = trial.opts.job.join("state.json");
    let original = fs::read_to_string(&path).unwrap();
    let changed = original.replacen(
        "\"pubkey\":",
        &format!("\"pubkey\":\"{}\",\"pubkey\":", fixture().pubkey),
        1,
    );
    assert_ne!(original, changed);
    fs::write(&path, changed).unwrap();
    assert_eq!(Job::read(&trial.opts.job).err(), Some("invalid-job"));
    retire_trial(trial).await;
}

#[tokio::test]
async fn owner_post_claim_backward_window_never_emits_prompt() {
    let trial = Trial::new().await;
    lifecycle_guard(&trial.peer, async {
        let (pipes, mut request, _reply) = pipes();
        let time = Rc::new(Cell::new(60));
        let changed = time.clone();
        let mut execution = Execution {
            signer_pipes: Some(pipes),
            clock: Some(Box::new(move || Ok(time.get()))),
            checkpoint: Some(Box::new(move |stage| {
                if stage == Stage::SignClaimDurable {
                    changed.set(59);
                }
                Ok(())
            })),
            ..Default::default()
        };
        let result = dispatch_with(&trial.opts, &mut execution).await;
        let mut bytes = Vec::new();
        drain_pipe(&mut request, &mut bytes).await.unwrap();
        assert!(
            bytes.is_empty(),
            "forbidden post-sync prompt, {} bytes: {}",
            bytes.len(),
            String::from_utf8_lossy(&bytes)
        );
        assert_eq!(result.err(), Some("not-due"));
        trial.snapshot("consumed", "unknown");
        assert_eq!(fresh(&trial.opts.job, "show").await["attempts"], json!([]));
        for action in ["run", "cancel"] {
            assert_eq!(
                fresh(&trial.opts.job, action).await["error"],
                "already-consumed"
            );
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(10), trial.peer.accept())
                .await
                .is_err()
        );
    })
    .await;
    retire_trial(trial).await;
}

// Tokio 1.54.2 advance updates its paused clock before its first yield.
// Poll once inside the work poll, then assert actual production Instant moved.
fn cross_finish(deadline: Instant, extra_ms: u64) {
    assert_eq!(Instant::now(), deadline - Duration::from_millis(1));
    if extra_ms != 0 {
        assert!(
            tokio::time::advance(Duration::from_millis(extra_ms))
                .now_or_never()
                .is_none()
        );
    }
    assert_eq!(
        Instant::now(),
        deadline - Duration::from_millis(1) + Duration::from_millis(extra_ms)
    );
}
#[tokio::test(start_paused = true)]
async fn adapter_finish_same_poll_before_deadline_succeeds() {
    let (mut pipes, mut request, mut reply) = pipes();
    pipes.request.writable().await.unwrap();
    pipes.finish = Some(Box::new(|deadline| cross_finish(deadline, 0)));
    let grant = grant();
    let event = fixture();
    let mut partial = false;
    let mut future =
        Box::pin(pipes.exchange(b"request\n", &grant, &event, quiet_stop(), &mut partial));
    assert!(future.as_mut().now_or_never().is_none());
    let mut buf = [0; 8];
    pipe_io(request.read_exact(&mut buf)).await.unwrap();
    reply.write_all(&response()).await.unwrap();
    drop(reply);
    tokio::time::advance(Duration::from_millis(499)).await;
    assert_eq!(
        ready_at_current_instant(future.as_mut()).await.unwrap().id,
        event.id
    );
}
#[tokio::test(start_paused = true)]
async fn owner_finish_same_poll_deadline_crossing_never_authorizes() {
    for extra_ms in [1, 2] {
        let trial = Trial::new().await;
        lifecycle_guard(&trial.peer, async {
            let (mut pipes, mut request, mut reply) = pipes();
            pipes.request.writable().await.unwrap();
            let reached = Rc::new(Cell::new(false));
            let seen = reached.clone();
            pipes.finish = Some(Box::new(move |deadline| {
                cross_finish(deadline, extra_ms);
                seen.set(true);
            }));
            let mut execution = Execution {
                signer_pipes: Some(pipes),
                clock: Some(Box::new(|| Ok(60))),
                ..Default::default()
            };
            let mut future = Box::pin(dispatch_with(&trial.opts, &mut execution));
            assert!(future.as_mut().now_or_never().is_none());
            use tokio::io::AsyncBufReadExt;
            let mut reader = tokio::io::BufReader::new(&mut request);
            let mut line = String::new();
            pipe_io(reader.read_line(&mut line)).await.unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap()["type"],
                "sign-request"
            );
            reply.write_all(&response()).await.unwrap();
            drop(reply);
            tokio::time::advance(Duration::from_millis(499)).await;
            // OS readiness may still be pending after advance yields. Drive
            // pending polls at exactly the same instant, never past the boundary.
            let before = Instant::now();
            let mut result = None;
            for _ in 0..1024 {
                assert_eq!(
                    Instant::now(),
                    before,
                    "clock moved while awaiting pipe readiness"
                );
                result = future.as_mut().now_or_never();
                if reached.get() {
                    break;
                }
                assert!(
                    result.is_none(),
                    "reply completed without verified finish hook"
                );
                tokio::task::yield_now().await;
            }
            assert!(reached.get(), "real verified reply completed work poll");
            let stored = Job::read(&trial.opts.job).unwrap();
            assert!(
                stored.row("show")["event"].is_null(),
                "deadline crossing saved signed event"
            );
            assert!(
                stored.attempts.is_none(),
                "deadline crossing reserved relay"
            );
            assert_eq!(
                result.expect("deadline refusal ready").err(),
                Some("signer-timeout")
            );
            drop(future);
            assert_eq!(stored.state, "consumed");
            assert_eq!(stored.deferred.as_ref().unwrap().signer, "failed");
            assert_eq!(stored.row("show")["signer_error"], "signer-timeout");
            let mut rest = Vec::new();
            drain_pipe(&mut request, &mut rest).await.unwrap();
            assert!(rest.is_empty());
            let before = fs::read(trial.opts.job.join("state.json")).unwrap();
            tokio::time::resume();
            let recovered = fresh(&trial.opts.job, "show").await;
            assert_eq!(recovered, stored.row("show"));
            for action in ["run", "cancel"] {
                assert_eq!(
                    fresh(&trial.opts.job, action).await["error"],
                    "already-consumed"
                );
            }
            assert_eq!(fs::read(trial.opts.job.join("state.json")).unwrap(), before);
            assert!(trial.peer.accept().now_or_never().is_none());
        })
        .await;
        retire_trial(trial).await;
        tokio::time::pause();
    }
}

#[tokio::test(start_paused = true)]
async fn adapter_ready_reply_stop_and_deadline_precedence() {
    for (elapsed, expected) in [(499, "interrupted"), (500, "signer-timeout")] {
        let (mut pipes, mut request, mut reply) = pipes();
        pipes.request.writable().await.unwrap();
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let read = flag.clone();
        let stop = futures::future::poll_fn(move |_| {
            if read.load(std::sync::atomic::Ordering::SeqCst) {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .boxed()
        .shared();
        let grant = grant();
        let event = fixture();
        let mut partial = false;
        let mut future = Box::pin(pipes.exchange(b"request\n", &grant, &event, stop, &mut partial));
        assert!(future.as_mut().now_or_never().is_none());
        let mut buf = [0; 8];
        pipe_io(request.read_exact(&mut buf)).await.unwrap();
        reply.write_all(&response()).await.unwrap();
        drop(reply);
        tokio::time::advance(Duration::from_millis(elapsed)).await;
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            ready_at_current_instant(future.as_mut()).await.err(),
            Some(expected)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn owner_stop_during_ready_reply_poll_refuses_signed_save() {
    let trial = Trial::new().await;
    lifecycle_guard(&trial.peer, async {
        let (mut pipes, mut request, mut reply) = pipes();
        pipes.request.writable().await.unwrap();
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let read = flag.clone();
        let stop = futures::future::poll_fn(move |_| {
            if read.load(std::sync::atomic::Ordering::SeqCst) {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .boxed()
        .shared();
        pipes.finish = Some(Box::new(move |deadline| {
            assert_eq!(Instant::now(), deadline - Duration::from_millis(1));
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }));
        let mut execution = Execution {
            signer_pipes: Some(pipes),
            stop: Some(stop),
            clock: Some(Box::new(|| Ok(60))),
            ..Default::default()
        };
        let mut future = Box::pin(dispatch_with(&trial.opts, &mut execution));
        assert!(future.as_mut().now_or_never().is_none());
        use tokio::io::AsyncBufReadExt;
        let mut reader = tokio::io::BufReader::new(&mut request);
        let mut line = String::new();
        pipe_io(reader.read_line(&mut line)).await.unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap()["type"],
            "sign-request"
        );
        reply.write_all(&response()).await.unwrap();
        drop(reply);
        tokio::time::advance(Duration::from_millis(499)).await;
        assert_eq!(
            ready_at_current_instant(future.as_mut()).await.err(),
            Some("interrupted")
        );
        drop(future);
        let mut rest = Vec::new();
        drain_pipe(&mut request, &mut rest).await.unwrap();
        assert!(rest.is_empty());
        trial.snapshot("consumed", "unknown");
        tokio::time::resume();
        lifecycle_guard(&trial.peer, async {
            assert_eq!(fresh(&trial.opts.job, "show").await["event"], Value::Null);
            for action in ["run", "cancel"] {
                assert_eq!(
                    fresh(&trial.opts.job, action).await["error"],
                    "already-consumed"
                );
            }
        })
        .await;
    })
    .await;
    retire_trial(trial).await;
}

async fn drain_pipe<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    bytes: &mut Vec<u8>,
) -> std::io::Result<usize> {
    tokio::time::timeout(Duration::from_secs(2), reader.read_to_end(bytes))
        .await
        .expect("owned pipe EOF deadline")
}

async fn pipe_io<T>(
    read: impl std::future::Future<Output = std::io::Result<T>>,
) -> std::io::Result<T> {
    tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .expect("owned pipe read deadline")
}

// Kernel data/EOF need an asynchronous readiness notification. Keep controlled
// time fixed while driving pending polls; never move past the tested boundary.
async fn ready_at_current_instant<F: std::future::Future>(
    mut future: std::pin::Pin<&mut F>,
) -> F::Output {
    let instant = Instant::now();
    for _ in 0..1024 {
        assert_eq!(
            Instant::now(),
            instant,
            "clock moved while awaiting pipe readiness"
        );
        if let Some(result) = future.as_mut().now_or_never() {
            return result;
        }
        tokio::task::yield_now().await;
    }
    panic!("owned pipe work did not become ready at controlled instant");
}
