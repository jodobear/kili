#![cfg(target_os = "linux")]
// Public signed fixture only. No signing, product scheduler helper or storage oracle.
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, accept_async,
    tungstenite::{Error as WsError, Message, error::ProtocolError},
};

fn event() -> Value {
    serde_json::from_str::<Value>(include_str!("../dev/publish.pinned.json")).unwrap()["fixtures"]
        [0]
    .clone()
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
async fn finish(child: Child) -> Output {
    timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("CLI exit deadline")
        .unwrap()
}
async fn run(args: &[&str], bytes: &[u8]) -> Output {
    let mut child = command(args).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(bytes)
        .await
        .expect("complete test input delivery");
    stdin.flush().await.unwrap();
    drop(stdin);
    finish(child).await
}
fn row(out: Output, exit: i32) -> Value {
    assert_eq!(
        out.status.code(),
        Some(exit),
        "contract exit; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.ends_with(b"\n"),
        "complete schedule JSONL required"
    );
    assert!(
        out.stdout.len() <= 524288 && out.stderr.len() <= 65536,
        "bounded test output"
    );
    assert!(!out.stderr.contains(&27));
    let raw = String::from_utf8(out.stdout).unwrap();
    assert_eq!(raw.lines().count(), 1);
    serde_json::from_str(raw.trim_end()).unwrap()
}
fn error(out: Output, exit: i32, code: &str) {
    assert_eq!(
        row(out, exit),
        json!({"type":"schedule", "action":"run", "error":code})
    );
}
struct Job {
    root: PathBuf,
    path: String,
    due: u64,
    expires: u64,
    urls: Vec<String>,
}
impl Job {
    async fn new(due: u64, expires: u64, urls: &[String]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::var_os("SCHEDULE_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!(
                "schedule-run-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let job = Self {
            path: root.join("job").to_str().unwrap().into(),
            root,
            due,
            expires,
            urls: urls.to_vec(),
        };
        let due = due.to_string();
        let expires = expires.to_string();
        let mut args = vec![
            "schedule",
            "create",
            "--job",
            &job.path,
            "--due",
            &due,
            "--expires",
            &expires,
        ];
        args.extend(urls.iter().map(String::as_str));
        assert_eq!(
            row(run(&args, event().to_string().as_bytes()).await, 0),
            json!({"type":"schedule", "action":"create", "state":"scheduled", "id":event()["id"], "error":null})
        );
        job.show("scheduled", None).await;
        job
    }
    fn args<'a>(&'a self, id: &'a str, url: &'a str) -> Vec<&'a str> {
        vec![
            "schedule",
            "run",
            "--job",
            &self.path,
            "--allow-id",
            id,
            "--timeout-ms",
            "3000",
            url,
        ]
    }
    fn start(&self, url: &str) -> Child {
        let id = event()["id"].as_str().unwrap().to_owned();
        let mut child = command(&self.args(&id, url)).spawn().unwrap();
        drop(child.stdin.take());
        child
    }
    async fn show(&self, state: &str, attempt: Option<Value>) {
        let mut expected = json!({"type":"schedule", "action":"show", "state":state, "id":event()["id"], "due":self.due, "expires":self.expires, "relays":self.urls, "event":event(), "error":null});
        if let Some(attempt) = attempt {
            expected["attempt"] = attempt;
        }
        assert_eq!(
            row(
                run(&["schedule", "show", "--job", &self.path], b"").await,
                0
            ),
            expected
        );
    }
    async fn rerun_refused(&self, url: &str, attempt: Value) {
        self.show("attempted", Some(attempt.clone())).await;
        let id = event()["id"].as_str().unwrap().to_owned();
        error(run(&self.args(&id, url), b"").await, 1, "already-attempted");
        self.show("attempted", Some(attempt)).await;
    }
    async fn cancel_refused(&self, attempt: Value) {
        self.show("attempted", Some(attempt.clone())).await;
        assert_eq!(
            row(
                run(&["schedule", "cancel", "--job", &self.path], b"").await,
                1
            ),
            json!({"type":"schedule", "action":"cancel", "error":"already-attempted"})
        );
        self.show("attempted", Some(attempt)).await;
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).expect("owned scratch cleanup");
    }
}
struct Peer {
    listener: TcpListener,
    url: String,
}
impl Peer {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        Self { listener, url }
    }
    async fn socket(&self, child: &mut Child) -> TcpStream {
        timeout(Duration::from_secs(4), async {
            tokio::select! {
                connection = self.listener.accept() => connection.unwrap().0,
                exit = child.wait() => panic!("authorized due run must contact owned peer before exit; got {exit:?}"),
            }
        }).await.expect("authorized due run contact deadline")
    }
    async fn receipt(&self, child: &mut Child) -> WebSocketStream<TcpStream> {
        let mut socket = timeout(
            Duration::from_secs(4),
            accept_async(self.socket(child).await),
        )
        .await
        .unwrap()
        .unwrap();
        let frame = timeout(Duration::from_secs(4), socket.next())
            .await
            .unwrap()
            .expect("one signed EVENT")
            .unwrap();
        let Message::Text(text) = frame else {
            panic!("expected EVENT text");
        };
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!(["EVENT", event()])
        );
        socket
    }
    async fn no_contact(&self) {
        assert!(
            timeout(Duration::from_millis(100), self.listener.accept())
                .await
                .is_err(),
            "unexpected queued or new connection"
        );
    }
}
fn attempt(url: &str, outcome: &str, message: Option<&str>) -> Value {
    json!({"relay":url, "outcome":outcome, "message":message})
}
fn result(out: Output, url: &str, outcome: &str, message: Option<&str>) {
    assert_eq!(
        row(out, if outcome == "accepted" { 0 } else { 1 }),
        json!({"type":"schedule", "action":"run", "state":"attempted", "id":event()["id"], "relay":url, "outcome":outcome, "message":message, "error":null})
    );
}
async fn ack(socket: &mut WebSocketStream<TcpStream>, accepted: bool, message: &str) {
    timeout(
        Duration::from_secs(2),
        socket.send(Message::text(
            json!(["OK", event()["id"], accepted, message]).to_string(),
        )),
    )
    .await
    .unwrap()
    .unwrap();
}
async fn teardown(mut socket: WebSocketStream<TcpStream>) {
    timeout(Duration::from_secs(2), async {
        while let Some(frame) = socket.next().await {
            match frame {
                Ok(Message::Close(_)) => break,
                Err(
                    WsError::ConnectionClosed
                    | WsError::AlreadyClosed
                    | WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake),
                ) => break,
                Err(WsError::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::UnexpectedEof
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::BrokenPipe
                    ) =>
                {
                    break;
                }
                Err(error) => panic!("invalid client transport after EVENT: {error}"),
                Ok(Message::Text(_)) => panic!("second EVENT forbidden"),
                Ok(Message::Ping(_) | Message::Pong(_)) => {
                    socket.flush().await.expect("transport control flush");
                }
                Ok(other) => panic!("unexpected client frame after EVENT: {other:?}"),
            }
        }
    })
    .await
    .expect("owned peer teardown deadline");
}

#[tokio::test]
async fn owned_websocket_peer_control() {
    let peer = Peer::new().await;
    timeout(Duration::from_secs(3), async {
        let server = async {
            let (stream, _) = peer.listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            let Message::Text(text) = socket.next().await.unwrap().unwrap() else {
                panic!("control requires Text EVENT");
            };
            assert_eq!(
                serde_json::from_str::<Value>(&text).unwrap(),
                json!(["EVENT", event()])
            );
            ack(&mut socket, true, "control").await;
        };
        let client = async {
            let (mut socket, _) = tokio_tungstenite::connect_async(&peer.url).await.unwrap();
            socket
                .send(Message::text(json!(["EVENT", event()]).to_string()))
                .await
                .unwrap();
            let Message::Text(text) = socket.next().await.unwrap().unwrap() else {
                panic!("control requires Text ACK");
            };
            assert_eq!(
                serde_json::from_str::<Value>(&text).unwrap(),
                json!(["OK", event()["id"], true, "control"])
            );
        };
        tokio::join!(server, client);
    })
    .await
    .expect("owned peer control deadline");
    peer.no_contact().await;
}

#[tokio::test]
async fn fixture_and_g1_cancel_control() {
    assert_eq!(
        row(run(&["verify"], event().to_string().as_bytes()).await, 0),
        json!({"type":"verify", "index":1, "valid":true, "id":event()["id"], "error":null})
    );
    let peer = Peer::new().await;
    let job = Job::new(0, u64::MAX, std::slice::from_ref(&peer.url)).await;
    for _ in 0..2 {
        assert_eq!(
            row(
                run(&["schedule", "cancel", "--job", &job.path], b"").await,
                0
            ),
            json!({"type":"schedule", "action":"cancel", "state":"cancelled", "id":event()["id"], "error":null})
        );
        job.show("cancelled", None).await;
    }
    peer.no_contact().await;
}

async fn terminal(outcome: &str) {
    let peer = Peer::new().await;
    let job = Job::new(0, u64::MAX, std::slice::from_ref(&peer.url)).await;
    let mut child = job.start(&peer.url);
    let mut socket = peer.receipt(&mut child).await;
    let message = if outcome == "unknown" {
        None
    } else {
        Some("ACK_\u{1b}\n\\literal")
    };
    if let Some(message) = message {
        ack(&mut socket, outcome == "accepted", message).await;
    } else {
        socket.close(None).await.unwrap();
    }
    result(finish(child).await, &peer.url, outcome, message);
    teardown(socket).await;
    let saved = attempt(&peer.url, outcome, message);
    job.show("attempted", Some(saved.clone())).await;
    job.cancel_refused(saved.clone()).await;
    peer.no_contact().await;
    job.rerun_refused(&peer.url, saved.clone()).await;
    job.cancel_refused(saved).await;
    peer.no_contact().await;
}
#[tokio::test]
async fn accepted_is_durable_without_second_send() {
    terminal("accepted").await;
}
#[tokio::test]
async fn rejected_is_durable_without_second_send() {
    terminal("rejected").await;
}
#[tokio::test]
async fn lost_ack_is_unknown_without_second_send() {
    terminal("unknown").await;
}

#[tokio::test]
async fn http_denial_is_unsent_without_retry() {
    let peer = Peer::new().await;
    let job = Job::new(0, u64::MAX, std::slice::from_ref(&peer.url)).await;
    let mut child = job.start(&peer.url);
    let mut socket = peer.socket(&mut child).await;
    timeout(Duration::from_secs(2), async {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let byte = socket.read_u8().await.unwrap();
            request.push(byte);
            assert!(request.len() <= 8192);
        }
        socket
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        socket.shutdown().await.unwrap();
    })
    .await
    .unwrap();
    drop(socket);
    result(finish(child).await, &peer.url, "unsent", None);
    let saved = attempt(&peer.url, "unsent", None);
    job.cancel_refused(saved.clone()).await;
    peer.no_contact().await;
    job.rerun_refused(&peer.url, saved.clone()).await;
    job.cancel_refused(saved).await;
    peer.no_contact().await;
}

async fn window_refusal(due: u64, expires: u64, code: &str) {
    let peer = Peer::new().await;
    let job = Job::new(due, expires, std::slice::from_ref(&peer.url)).await;
    if code == "cancelled" {
        assert_eq!(
            row(
                run(&["schedule", "cancel", "--job", &job.path], b"").await,
                0
            )["state"],
            "cancelled"
        );
    }
    let id = event()["id"].as_str().unwrap().to_owned();
    let out = run(&job.args(&id, &peer.url), b"").await;
    peer.no_contact().await;
    job.show(
        if code == "cancelled" {
            "cancelled"
        } else {
            "scheduled"
        },
        None,
    )
    .await;
    error(out, 1, code);
}
#[tokio::test]
async fn before_due_has_zero_contact() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    window_refusal(now + 3600, now + 7200, "not-due").await;
}
#[tokio::test]
async fn expired_has_zero_contact() {
    window_refusal(0, 1, "expired").await;
}
#[tokio::test]
async fn cancelled_has_zero_contact() {
    window_refusal(0, u64::MAX, "cancelled").await;
}

async fn grant_refusal(case: &str) {
    let peer = Peer::new().await;
    let other = Peer::new().await;
    let job = Job::new(0, u64::MAX, std::slice::from_ref(&peer.url)).await;
    let id = event()["id"].as_str().unwrap().to_owned();
    let wrong_id = "0".repeat(64);
    let mut args = job.args(&id, &peer.url);
    let code = match case {
        "missing-id" => {
            args.drain(4..6);
            "invalid-arguments"
        }
        "missing-url" => {
            args.pop();
            "invalid-arguments"
        }
        "wrong-id" => {
            args = job.args(&wrong_id, &peer.url);
            "permission-denied"
        }
        "wrong-url" => {
            args = job.args(&id, &other.url);
            "permission-denied"
        }
        "public-url" => {
            args.push("wss://first.example.org/");
            "invalid-policy"
        }
        "public-grant" => {
            args.extend(["--public-read", "wss://first.example.org/"]);
            "invalid-arguments"
        }
        _ => unreachable!(),
    };
    let out = run(&args, b"").await;
    peer.no_contact().await;
    other.no_contact().await;
    job.show("scheduled", None).await;
    error(out, 2, code);
}
#[tokio::test]
async fn missing_id_has_zero_contact() {
    grant_refusal("missing-id").await;
}
#[tokio::test]
async fn missing_url_has_zero_contact() {
    grant_refusal("missing-url").await;
}
#[tokio::test]
async fn wrong_id_has_zero_contact() {
    grant_refusal("wrong-id").await;
}
#[tokio::test]
async fn wrong_destination_has_zero_contact() {
    grant_refusal("wrong-url").await;
    grant_refusal("public-url").await;
    grant_refusal("public-grant").await;
}

#[tokio::test]
async fn multiple_stored_destinations_refused_without_partial_dispatch() {
    let peer = Peer::new().await;
    let other = Peer::new().await;
    let job = Job::new(0, u64::MAX, &[peer.url.clone(), other.url.clone()]).await;
    let id = event()["id"].as_str().unwrap().to_owned();
    let out = run(&job.args(&id, &peer.url), b"").await;
    peer.no_contact().await;
    other.no_contact().await;
    job.show("scheduled", None).await;
    error(out, 2, "invalid-policy");
}

#[tokio::test]
async fn competing_executor_cannot_send_while_first_waits_for_ack() {
    let peer = Peer::new().await;
    let job = Job::new(0, u64::MAX, std::slice::from_ref(&peer.url)).await;
    let mut first = job.start(&peer.url);
    let mut socket = peer.receipt(&mut first).await;
    let id = event()["id"].as_str().unwrap().to_owned();
    let contender = run(&job.args(&id, &peer.url), b"").await;
    peer.no_contact().await;
    error(contender, 1, "storage-failed");
    assert_eq!(
        row(run(&["schedule", "show", "--job", &job.path], b"").await, 1),
        json!({"type":"schedule", "action":"show", "error":"storage-failed"})
    );
    let cancel = timeout(
        Duration::from_millis(750),
        run(&["schedule", "cancel", "--job", &job.path], b""),
    )
    .await
    .expect("cancel must fail nonblocking while owner waits for ACK");
    assert_eq!(
        row(cancel, 1),
        json!({"type":"schedule", "action":"cancel", "error":"storage-failed"})
    );
    assert!(
        first.try_wait().unwrap().is_none(),
        "failed cancel must preserve active owner"
    );
    peer.no_contact().await;
    ack(&mut socket, true, "winner").await;
    result(finish(first).await, &peer.url, "accepted", Some("winner"));
    teardown(socket).await;
    let saved = attempt(&peer.url, "accepted", Some("winner"));
    job.cancel_refused(saved.clone()).await;
    peer.no_contact().await;
    job.rerun_refused(&peer.url, saved.clone()).await;
    job.cancel_refused(saved).await;
    peer.no_contact().await;
}

#[tokio::test]
async fn killed_after_receipt_before_ack_recovers_unknown_and_never_resends() {
    let peer = Peer::new().await;
    let job = Job::new(0, u64::MAX, std::slice::from_ref(&peer.url)).await;
    let mut child = job.start(&peer.url);
    let socket = peer.receipt(&mut child).await;
    // Receipt, not a timer, proves send occurred. Peer has sent no ACK.
    child.start_kill().unwrap();
    assert!(
        !timeout(Duration::from_secs(3), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    drop(socket);
    let saved = attempt(&peer.url, "unknown", None);
    job.show("attempted", Some(saved.clone())).await;
    job.cancel_refused(saved.clone()).await;
    peer.no_contact().await;
    job.rerun_refused(&peer.url, saved.clone()).await;
    job.cancel_refused(saved).await;
    peer.no_contact().await;
}

async fn silent_or_dirty_ack(dirty: bool) {
    let peer = Peer::new().await;
    let job = Job::new(0, u64::MAX, std::slice::from_ref(&peer.url)).await;
    let started = Instant::now();
    let mut child = job.start(&peer.url);
    let mut socket = peer.receipt(&mut child).await;
    if dirty {
        for frame in [
            json!(["OK", "0".repeat(64), true, "wrong-id"]),
            json!(["OK", event()["id"], "true", "malformed"]),
        ] {
            timeout(
                Duration::from_secs(1),
                socket.send(Message::text(frame.to_string())),
            )
            .await
            .unwrap()
            .unwrap();
        }
    }
    // Keep socket open and send no matching ACK. Real publication timeout only.
    let out = finish(child).await;
    assert!(
        started.elapsed() >= Duration::from_millis(2800),
        "silent peer must not produce an early terminal before 3000ms timeout, allowing 200ms timing tolerance"
    );
    result(out, &peer.url, "unknown", None);
    teardown(socket).await;
    let saved = attempt(&peer.url, "unknown", None);
    job.cancel_refused(saved.clone()).await;
    peer.no_contact().await;
    job.rerun_refused(&peer.url, saved.clone()).await;
    job.cancel_refused(saved).await;
    peer.no_contact().await;
}

#[tokio::test]
async fn received_then_silent_until_timeout_is_unknown_without_retry() {
    silent_or_dirty_ack(false).await;
}

#[tokio::test]
async fn wrong_id_and_malformed_ack_then_silence_never_accept() {
    silent_or_dirty_ack(true).await;
}

#[path = "../acceptance/g3.rs"]
mod g3;
