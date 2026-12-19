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
    time::{Duration, SystemTime, UNIX_EPOCH},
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
    serde_json::from_str::<Value>(include_str!("../fixtures/publish.pinned.json")).unwrap()["fixtures"]
        [0]
    .clone()
}
fn command(args: &[&str]) -> Command {
    let mut cmd = Command::new(std::env::var("CLI_UNDER_TEST").expect("sealed runner CLI"));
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
    listener: ClosingListener,
    url: String,
}
impl Peer {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        Self {
            listener: ClosingListener(Some(listener)),
            url,
        }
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
struct ClosingListener(Option<TcpListener>);
impl std::ops::Deref for ClosingListener {
    type Target = TcpListener;
    fn deref(&self) -> &TcpListener {
        self.0.as_ref().unwrap()
    }
}
impl Drop for ClosingListener {
    fn drop(&mut self) {
        let listener = self.0.take().unwrap();
        let addr = listener.local_addr().unwrap();
        let queued = listener.accept().now_or_never().is_some();
        drop(listener);
        let refused =
            std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err();
        if !std::thread::panicking() {
            assert!(!queued, "late queued contact at teardown");
            assert!(refused, "owned listener survived close");
        }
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

// G4 independent public-process acceptance. Storage layout deliberately opaque.
use futures::{FutureExt, stream::FuturesUnordered};
use std::future::Future;
use tokio::io::{AsyncBufReadExt, BufReader};

async fn guarded<T>(peers: &[Peer], op: impl Future<Output = T>) -> Result<T, &'static str> {
    let mut accepts: FuturesUnordered<_> = peers.iter().map(|p| p.listener.accept()).collect();
    tokio::pin!(op);
    tokio::select! { biased;
        got = accepts.next(), if !peers.is_empty() => { got.unwrap().unwrap(); Err("early-contact") }
        value = &mut op => {
            if !peers.is_empty() && accepts.next().now_or_never().flatten().is_some() {
                Err("early-contact")
            } else { Ok(value) }
        }
    }
}
fn draft() -> Value {
    let mut e = event();
    e.as_object_mut().unwrap().remove("id");
    e.as_object_mut().unwrap().remove("sig");
    e
}
fn correlation() -> String {
    // Host-owned unique nonsecret value. No entropy/authentication claim.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!(
        "{:032x}{:016x}{:016x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
struct Intent<'a> {
    peers: &'a [Peer],
    old: Job,
}
impl<'a> Intent<'a> {
    fn blank(peers: &'a [Peer], due: u64, expires: u64) -> Self {
        let urls: Vec<_> = peers.iter().map(|p| p.url.clone()).collect();
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = PathBuf::from(std::env::var_os("SCHEDULE_TEST_ROOT").unwrap()).join(format!(
            "g4-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self {
            peers,
            old: Job {
                path: root.join("job").to_str().unwrap().into(),
                root,
                due,
                expires,
                urls: urls.to_vec(),
            },
        }
    }
    fn create_args(&self) -> Vec<String> {
        let mut a = vec![
            "schedule".into(),
            "create".into(),
            "--mode".into(),
            "sign-later".into(),
            "--job".into(),
            self.old.path.clone(),
            "--due".into(),
            self.old.due.to_string(),
            "--expires".into(),
            self.old.expires.to_string(),
        ];
        a.extend(self.old.urls.clone());
        a
    }
    async fn new(peers: &'a [Peer], due: u64, expires: u64) -> Self {
        let j = Self::blank(peers, due, expires);
        let a = j.create_args();
        let refs = a.iter().map(String::as_str).collect::<Vec<_>>();
        let out = guarded(peers, run(&refs, draft().to_string().as_bytes()))
            .await
            .unwrap();
        assert_eq!(
            row(out, 0),
            json!({"type":"schedule","action":"create","mode":"sign-later","state":"scheduled","id":event()["id"],"error":null})
        );
        j.show("scheduled", "unrequested", Value::Null, vec![], Value::Null)
            .await;
        j
    }
    fn args(&self, token: &str, budget: u64) -> Vec<String> {
        let mut a = vec![
            "schedule".into(),
            "run".into(),
            "--mode".into(),
            "sign-later".into(),
            "--job".into(),
            self.old.path.clone(),
            "--allow-id".into(),
            event()["id"].as_str().unwrap().into(),
            "--allow-pubkey".into(),
            event()["pubkey"].as_str().unwrap().into(),
            "--correlation".into(),
            token.into(),
            "--signer-stdio".into(),
            "--signer-timeout-ms".into(),
            budget.to_string(),
            "--timeout-ms".into(),
            "700".into(),
        ];
        a.extend(self.old.urls.clone());
        a
    }
    fn start(&self, token: &str, budget: u64) -> Host {
        let a = self.args(token, budget);
        Host::start(&a)
    }
    fn request(&self, token: &str) -> Value {
        json!({"type":"sign-request","version":1,"correlation":token,"mode":"sign-later","id":event()["id"],"pubkey":event()["pubkey"],"draft":draft(),"due":self.old.due,"expires":self.old.expires,"relays":self.old.urls})
    }
    async fn show(
        &self,
        state: &str,
        signer: &str,
        e: Value,
        attempts: Vec<Value>,
        signer_error: Value,
    ) {
        assert_eq!(
            row(
                guarded(
                    self.peers,
                    run(&["schedule", "show", "--job", &self.old.path], b"")
                )
                .await
                .unwrap(),
                0
            ),
            json!({"type":"schedule","action":"show","mode":"sign-later","state":state,"id":event()["id"],"due":self.old.due,"expires":self.old.expires,"relays":self.old.urls,"draft":draft(),"event":e,"signer":signer,"signer_error":signer_error,"attempts":attempts,"error":null})
        );
    }
    async fn consumed(
        &self,
        peers: &[Peer],
        signer: &str,
        e: Value,
        attempts: Vec<Value>,
        signer_error: Value,
    ) {
        self.show(
            if attempts.is_empty() {
                "consumed"
            } else {
                "attempted"
            },
            signer,
            e.clone(),
            attempts.clone(),
            signer_error.clone(),
        )
        .await;
        let a = self.args(&correlation(), 300);
        let refs = a.iter().map(String::as_str).collect::<Vec<_>>();
        g4_error(
            guarded(peers, run(&refs, b"")).await.unwrap(),
            1,
            "already-consumed",
        );
        assert_eq!(
            row(
                guarded(
                    peers,
                    run(&["schedule", "cancel", "--job", &self.old.path], b"")
                )
                .await
                .unwrap(),
                1
            ),
            json!({"type":"schedule","action":"cancel","error":"already-consumed"})
        );
        self.show(
            if attempts.is_empty() {
                "consumed"
            } else {
                "attempted"
            },
            signer,
            e,
            attempts,
            signer_error,
        )
        .await;
    }
}
struct Host {
    child: Child,
    input: Option<tokio::process::ChildStdin>,
    output: BufReader<tokio::process::ChildStdout>,
}
impl Host {
    fn start(args: &[String]) -> Self {
        let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
        let mut child = command(&refs).spawn().unwrap();
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
        }
    }
    async fn request(&mut self) -> Value {
        let mut b = vec![];
        timeout(
            Duration::from_secs(2),
            (&mut self.output).take(131073).read_until(b'\n', &mut b),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            b.len() <= 131072 && b.ends_with(b"\n"),
            "complete bounded signer request"
        );
        serde_json::from_slice(&b).unwrap()
    }
    async fn write(&mut self, bytes: &[u8], eof: bool) {
        let input = self.input.as_mut().unwrap();
        timeout(Duration::from_secs(1), input.write_all(bytes))
            .await
            .unwrap()
            .unwrap();
        input.flush().await.unwrap();
        if eof {
            drop(self.input.take());
        }
    }
    async fn finish(mut self) -> Output {
        drop(self.input.take());
        let mut b = vec![];
        timeout(
            Duration::from_secs(5),
            (&mut self.output)
                .take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut b),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(b.len() <= 4 * 1024 * 1024);
        let mut out = finish(self.child).await;
        out.stdout = b;
        out
    }
}
fn signed(token: &str, e: Value) -> Value {
    json!({"type":"sign-response","version":1,"correlation":token,"status":"signed","event":e})
}
fn response(token: &str) -> Vec<u8> {
    format!("{}\n", signed(token, event())).into_bytes()
}
async fn peers(n: usize) -> Vec<Peer> {
    let mut p = vec![];
    for _ in 0..n {
        p.push(Peer::new().await);
    }
    p
}
fn verify_literal(s: &str) -> Value {
    let v: Value = serde_json::from_str(s).unwrap();
    let e: applecider::Event = serde_json::from_value(v.clone()).unwrap();
    applecider::VerifiedEvent::try_from(e).unwrap();
    v
}

#[tokio::test]
async fn control_public_fixtures_verify_and_are_distinct() {
    let base = verify_literal(include_str!("../fixtures/unusual_tags.json"));
    assert_eq!(base, event());
    let same = verify_literal(include_str!("../fixtures/max_kind.json"));
    assert_eq!(same["pubkey"], base["pubkey"]);
    assert_ne!(same["id"], base["id"]);
    let wrong = verify_literal(include_str!("../fixtures/network_note.json"));
    assert_ne!(wrong["pubkey"], base["pubkey"]);
}
#[tokio::test]
async fn control_legacy_create_cancel_unchanged() {
    let p = peers(1).await;
    let j = Job::new(0, u64::MAX, &[p[0].url.clone()]).await;
    assert_eq!(
        row(run(&["schedule", "cancel", "--job", &j.path], b"").await, 0),
        json!({"type":"schedule","action":"cancel","state":"cancelled","id":event()["id"],"error":null})
    );
    j.show("cancelled", None).await;
}
#[tokio::test]
async fn control_guard_detects_queued_and_concurrent_contact() {
    let p = peers(2).await;
    let socket = TcpStream::connect(p[1].listener.local_addr().unwrap())
        .await
        .unwrap();
    assert_eq!(guarded(&p, async { 7 }).await, Err("early-contact"));
    drop(socket);
    assert_eq!(guarded(&p, async { 7 }).await, Ok(7));
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (result, socket) = tokio::join!(
        guarded(&p, async {
            tx.send(()).unwrap();
            std::future::pending::<()>().await
        }),
        async {
            rx.await.unwrap();
            TcpStream::connect(p[0].listener.local_addr().unwrap())
                .await
                .unwrap()
        }
    );
    assert_eq!(result, Err("early-contact"));
    drop(socket);
}
#[tokio::test]
async fn g4_create_show_cancel_exact_intent() {
    let p = peers(1).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    for _ in 0..2 {
        assert_eq!(
            row(
                guarded(&p, run(&["schedule", "cancel", "--job", &j.old.path], b""))
                    .await
                    .unwrap(),
                0
            ),
            json!({"type":"schedule","action":"cancel","mode":"sign-later","state":"cancelled","id":event()["id"],"error":null})
        );
        j.show("cancelled", "unrequested", Value::Null, vec![], Value::Null)
            .await;
    }
    let a = j.args(&correlation(), 300);
    g4_error(
        guarded(
            &p,
            run(&a.iter().map(String::as_str).collect::<Vec<_>>(), b""),
        )
        .await
        .unwrap(),
        1,
        "cancelled",
    );
}
#[tokio::test]
async fn g4_strict_draft_table() {
    let p = peers(1).await;
    let mut cases = vec![
        event().to_string(),
        "{".into(),
        format!("{} {{}}", draft()),
        format!("{{\"content\":\"x\",{}", &draft().to_string()[1..]),
        format!("{{\"con\\u0074ent\":\"x\",{}", &draft().to_string()[1..]),
    ];
    for field in ["pubkey", "created_at", "kind", "tags", "content"] {
        let mut d = draft();
        d.as_object_mut().unwrap().remove(field);
        cases.push(d.to_string());
    }
    for (k, v) in [
        ("created_at", json!(-1)),
        ("kind", json!(65536)),
        ("tags", json!([[]])),
        ("pubkey", json!("0")),
        ("extra", json!(true)),
        ("sig", json!("0")),
        ("created_at", json!(1.5)),
    ] {
        let mut d = draft();
        d[k] = v;
        cases.push(d.to_string());
    }
    for bytes in cases {
        let j = Intent::blank(&p, 0, u64::MAX);
        let a = j.create_args();
        assert_eq!(
            row(
                guarded(
                    &p,
                    run(
                        &a.iter().map(String::as_str).collect::<Vec<_>>(),
                        bytes.as_bytes()
                    )
                )
                .await
                .unwrap(),
                2
            ),
            json!({"type":"schedule","action":"create","error":"invalid-event"})
        );
        assert!(!PathBuf::from(&j.old.path).exists());
    }
}
async fn positive(n: usize, mixed: bool) {
    let p = peers(n).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    let token = correlation();
    let mut h = j.start(&token, 3000);
    assert_eq!(guarded(&p, h.request()).await.unwrap(), j.request(&token));
    guarded(&p, h.write(&response(&token), false))
        .await
        .unwrap();
    // Complete valid row without EOF must remain inert.
    guarded(&p, async {
        assert!(
            timeout(Duration::from_millis(80), h.child.wait())
                .await
                .is_err()
        );
    })
    .await
    .unwrap();
    drop(h.input.take());
    let mut sockets = vec![];
    let mut expected = vec![];
    for i in 0..n {
        let mut socket = guarded(&p[i + 1..], p[i].receipt(&mut h.child))
            .await
            .unwrap();
        let ok = !(mixed && i == 1);
        ack(&mut socket, ok, "fixture replay").await;
        expected.push(attempt(
            &p[i].url,
            if ok { "accepted" } else { "rejected" },
            Some("fixture replay"),
        ));
        sockets.push(socket);
    }
    let out = guarded(&p, h.finish()).await.unwrap();
    assert_eq!(
        row(out, if mixed { 1 } else { 0 }),
        json!({"type":"schedule","action":"run","mode":"sign-later","state":"attempted","id":event()["id"],"attempts":expected,"error":null})
    );
    guarded(&p, async {
        for s in sockets {
            teardown(s).await;
        }
    })
    .await
    .unwrap();
    j.consumed(&p, "signed", event(), expected, Value::Null)
        .await;
}
#[tokio::test]
async fn g4_single_valid_response_through_eof() {
    positive(1, false).await;
}
#[tokio::test]
async fn g4_eight_ordered_mixed_response() {
    positive(8, true).await;
}
async fn failure(case: &str) {
    let p = peers(2).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    let token = correlation();
    let started = std::time::Instant::now();
    let mut h = j.start(&token, 500);
    assert_eq!(guarded(&p, h.request()).await.unwrap(), j.request(&token));
    let request_elapsed = started.elapsed();
    let mut bytes = response(&token);
    let mut eof = true;
    let mut code = "invalid-signer-response";
    let mut exit = 2;
    match case {
        "same-key" => {
            bytes = format!(
                "{}\n",
                signed(
                    &token,
                    verify_literal(include_str!("../fixtures/max_kind.json"))
                )
            )
            .into_bytes()
        }
        "wrong-key" => {
            bytes = format!(
                "{}\n",
                signed(
                    &token,
                    verify_literal(include_str!("../fixtures/network_note.json"))
                )
            )
            .into_bytes()
        }
        "forged" => {
            let mut e = event();
            e["content"] = json!("do not echo this");
            bytes = format!("{}\n", signed(&token, e)).into_bytes();
        }
        "correlation" => bytes = response(&correlation()),
        "created-at" | "tags" | "signature" => {
            let mut e = event();
            match case {
                "created-at" => e["created_at"] = json!(1700000001u64),
                "tags" => e["tags"].as_array_mut().unwrap().swap(0, 1),
                _ => e["sig"] = json!("0".repeat(128)),
            };
            bytes = format!("{}\n", signed(&token, e)).into_bytes();
        }
        "version" => {
            let mut r = signed(&token, event());
            r["version"] = json!(2);
            bytes = format!("{r}\n").into_bytes();
        }
        "event-duplicate" => {
            let e = format!("{{\"content\":\"x\",{}", &event().to_string()[1..]);
            bytes=format!("{{\"type\":\"sign-response\",\"version\":1,\"correlation\":\"{token}\",\"status\":\"signed\",\"event\":{e}}}\n").into_bytes();
        }
        "missing-event" => {
            let mut r = signed(&token, event());
            r.as_object_mut().unwrap().remove("event");
            bytes = format!("{r}\n").into_bytes();
        }
        "denied-event" => {
            let mut r = signed(&token, event());
            r["status"] = json!("denied");
            bytes = format!("{r}\n").into_bytes();
        }
        "utf8" => bytes = vec![255, b'\n'],
        "duplicate" => {
            bytes = format!(
                "{{\"status\":\"signed\",{}",
                &String::from_utf8(bytes).unwrap()[1..]
            )
            .into_bytes()
        }
        "escaped-duplicate" => {
            bytes = format!(
                "{{\"sta\\u0074us\":\"signed\",{}",
                &String::from_utf8(bytes).unwrap()[1..]
            )
            .into_bytes()
        }
        "unknown" => {
            let mut r = signed(&token, event());
            r["command"] = json!("do not echo this");
            bytes = format!("{r}\n").into_bytes();
        }
        "extra" => {
            bytes.extend(response(&token));
        }
        "trailing" => bytes.extend(b"x"),
        "wire-excess" => bytes.resize(131073, b' '),
        "malformed" => bytes = b"{\n".to_vec(),
        "truncated" => bytes.truncate(bytes.len() / 2),
        "missing-lf" => {
            bytes.pop();
        }
        "partial-open" | "missing-lf-open" => {
            if case == "partial-open" {
                bytes.truncate(bytes.len() / 2);
            } else {
                bytes.pop();
            }
            eof = false;
            code = "signer-timeout";
            exit = 1;
        }
        "eof" => {
            bytes.clear();
            code = "signer-unavailable";
            exit = 1;
        }
        "timeout" => {
            bytes.clear();
            eof = false;
            code = "signer-timeout";
            exit = 1;
        }
        "no-eof" => {
            eof = false;
            code = "signer-timeout";
            exit = 1;
        }
        "denied" | "unavailable" => {
            bytes = format!(
                "{}\n",
                json!({"type":"sign-response","version":1,"correlation":token,"status":case})
            )
            .into_bytes();
            code = if case == "denied" {
                "permission-denied"
            } else {
                "signer-unavailable"
            };
            exit = if case == "denied" { 2 } else { 1 };
        }
        _ => panic!("unknown case"),
    }
    guarded(&p, h.write(&bytes, eof)).await.unwrap();
    // Keep writer live in timeout/no-EOF cases until child exits.
    let out = guarded(&p, async {
        if !eof {
            timeout(Duration::from_secs(2), h.child.wait())
                .await
                .unwrap()
                .unwrap();
        }
        h.finish().await
    })
    .await
    .unwrap();
    if code == "signer-timeout" {
        assert!(
            request_elapsed <= Duration::from_millis(200),
            "host request delayed; lower-bound evidence inconclusive"
        );
        assert!(
            started.elapsed() >= Duration::from_millis(450),
            "signer timeout returned early; 500ms budget, 50ms tolerance"
        );
    }
    assert!(!String::from_utf8_lossy(&out.stderr).contains("do not echo this"));
    g4_error(out, exit, code);
    j.consumed(&p, "failed", Value::Null, vec![], json!(code))
        .await;
}
macro_rules! fail_cases {($($name:ident => $case:literal),*)=>{$(#[tokio::test] async fn $name(){failure($case).await;})*};}
fail_cases!(g4_reply_wire_first_excess=>"wire-excess",g4_missing_lf_eof=>"missing-lf",g4_partial_response_open=>"partial-open",g4_missing_lf_open=>"missing-lf-open",g4_created_at_edit=>"created-at",g4_tags_edit=>"tags",g4_signature_edit=>"signature",g4_version=>"version",g4_duplicate_event_field=>"event-duplicate",g4_missing_event=>"missing-event",g4_denied_with_event=>"denied-event",g4_invalid_utf8=>"utf8",g4_same_key_different_valid_event=>"same-key",g4_wrong_key_valid_event=>"wrong-key",g4_forged=>"forged",g4_wrong_correlation=>"correlation",g4_duplicate=>"duplicate",g4_escaped_duplicate=>"escaped-duplicate",g4_unknown_reply_field=>"unknown",g4_extra_response=>"extra",g4_trailing=>"trailing",g4_malformed=>"malformed",g4_truncated=>"truncated",g4_eof=>"eof",g4_timeout=>"timeout",g4_no_eof=>"no-eof",g4_denied=>"denied",g4_unavailable=>"unavailable");
#[tokio::test]
async fn g4_contention_kill_recovery_no_repeat() {
    let p = peers(2).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    let token = correlation();
    let mut h = j.start(&token, 3000);
    assert_eq!(guarded(&p, h.request()).await.unwrap(), j.request(&token));
    guarded(&p, async {
        let a = j.args(&correlation(), 250);
        g4_error(
            timeout(
                Duration::from_millis(750),
                run(&a.iter().map(String::as_str).collect::<Vec<_>>(), b""),
            )
            .await
            .unwrap(),
            1,
            "storage-failed",
        );
        for action in ["show", "cancel"] {
            assert_eq!(
                row(
                    timeout(
                        Duration::from_millis(750),
                        run(&["schedule", action, "--job", &j.old.path], b"")
                    )
                    .await
                    .unwrap(),
                    1
                ),
                json!({"type":"schedule","action":action,"error":"storage-failed"})
            );
        }
        assert!(h.child.try_wait().unwrap().is_none());
        h.child.start_kill().unwrap();
        timeout(Duration::from_secs(2), h.child.wait())
            .await
            .unwrap()
            .unwrap();
        drop(h.input.take());
    })
    .await
    .unwrap();
    j.consumed(&p, "unknown", Value::Null, vec![], Value::Null)
        .await;
}
#[tokio::test]
async fn g4_bad_grants_no_request_no_contact() {
    let p = peers(2).await;
    for case in [
        "key",
        "id",
        "order",
        "mode",
        "missing-key",
        "missing-mode",
        "token",
        "budget",
    ] {
        let j = Intent::new(&p, 0, u64::MAX).await;
        let mut a = j.args(&correlation(), 250);
        let mut code = "permission-denied";
        match case {
            "key" => a[9] = "0".repeat(64),
            "id" => a[7] = "0".repeat(64),
            "order" => {
                let n = a.len();
                a.swap(n - 1, n - 2);
            }
            "mode" => {
                a[3] = "signed".into();
                code = "invalid-arguments";
            }
            "missing-mode" => {
                a.drain(2..4);
                code = "invalid-arguments";
            }
            "missing-key" => {
                a.drain(8..10);
                code = "invalid-arguments";
            }
            "token" => {
                a[11] = "A".repeat(64);
                code = "invalid-arguments";
            }
            "budget" => {
                a[14] = "0".into();
                code = "invalid-arguments";
            }
            _ => unreachable!(),
        }
        g4_error(
            guarded(
                &p,
                run(&a.iter().map(String::as_str).collect::<Vec<_>>(), b""),
            )
            .await
            .unwrap(),
            2,
            code,
        );
        j.show("scheduled", "unrequested", Value::Null, vec![], Value::Null)
            .await;
    }
}
#[tokio::test]
async fn g4_window_refusals_leave_unclaimed() {
    let p = peers(1).await;
    for (due, expires, code) in [(u64::MAX - 1, u64::MAX, "not-due"), (0, 1, "expired")] {
        let j = Intent::new(&p, due, expires).await;
        let a = j.args(&correlation(), 250);
        g4_error(
            guarded(
                &p,
                run(&a.iter().map(String::as_str).collect::<Vec<_>>(), b""),
            )
            .await
            .unwrap(),
            1,
            code,
        );
        j.show("scheduled", "unrequested", Value::Null, vec![], Value::Null)
            .await;
    }
}
#[tokio::test]
async fn g4_sigint_during_signer_wait_consumes_without_attempt() {
    let p = peers(2).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    let token = correlation();
    let mut h = j.start(&token, 3000);
    assert_eq!(guarded(&p, h.request()).await.unwrap(), j.request(&token));
    guarded(&p, async {
        let pid = h.child.id().unwrap().to_string();
        assert!(
            Command::new("kill")
                .args(["-INT", &pid])
                .status()
                .await
                .unwrap()
                .success()
        );
        timeout(Duration::from_secs(2), h.child.wait())
            .await
            .unwrap()
            .unwrap();
    })
    .await
    .unwrap();
    g4_error(guarded(&p, h.finish()).await.unwrap(), 1, "interrupted");
    j.consumed(&p, "failed", Value::Null, vec![], json!("interrupted"))
        .await;
}
#[tokio::test]
async fn g4_late_response_cannot_revive_timed_out_claim() {
    let p = peers(1).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    let token = correlation();
    let started = std::time::Instant::now();
    let mut h = j.start(&token, 500);
    assert_eq!(guarded(&p, h.request()).await.unwrap(), j.request(&token));
    let request_elapsed = started.elapsed();
    guarded(&p, async {
        timeout(Duration::from_secs(2), h.child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            h.input
                .as_mut()
                .unwrap()
                .write_all(&response(&token))
                .await
                .is_err(),
            "late reply endpoint must close"
        );
    })
    .await
    .unwrap();
    assert!(
        request_elapsed <= Duration::from_millis(200),
        "request scheduling inconclusive"
    );
    assert!(
        started.elapsed() >= Duration::from_millis(450),
        "late-reply test must reject immediate timeout"
    );
    g4_error(guarded(&p, h.finish()).await.unwrap(), 1, "signer-timeout");
    j.consumed(&p, "failed", Value::Null, vec![], json!("signer-timeout"))
        .await;
}
#[tokio::test]
async fn g4_oversize_reply_is_bounded_and_terminal() {
    let p = peers(1).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    let token = correlation();
    let mut h = j.start(&token, 1000);
    assert_eq!(guarded(&p, h.request()).await.unwrap(), j.request(&token));
    guarded(&p, async {
        let input = h.input.as_mut().unwrap();
        let bytes = vec![b' '; 131073];
        match timeout(Duration::from_secs(2), input.write_all(&bytes))
            .await
            .unwrap()
        {
            Ok(()) => {}
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe),
        }
        drop(h.input.take());
    })
    .await
    .unwrap();
    g4_error(
        guarded(&p, h.finish()).await.unwrap(),
        2,
        "invalid-signer-response",
    );
    j.consumed(
        &p,
        "failed",
        Value::Null,
        vec![],
        json!("invalid-signer-response"),
    )
    .await;
}
#[tokio::test]
async fn g4_pipe_type_refusal_precedes_claim() {
    let p = peers(1).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    let a = j.args(&correlation(), 300);
    let file = PathBuf::from(&j.old.root).join("response");
    fs::write(&file, b"").unwrap();
    let mut cmd = command(&a.iter().map(String::as_str).collect::<Vec<_>>());
    cmd.stdin(fs::File::open(file).unwrap());
    g4_error(
        guarded(&p, finish(cmd.spawn().unwrap())).await.unwrap(),
        2,
        "invalid-policy",
    );
    j.show("scheduled", "unrequested", Value::Null, vec![], Value::Null)
        .await;
}
#[tokio::test]
async fn g4_private_permission_refusal_precedes_request() {
    use std::os::unix::fs::PermissionsExt;
    let p = peers(1).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    let a = j.args(&correlation(), 300);
    fs::set_permissions(&j.old.path, fs::Permissions::from_mode(0o755)).unwrap();
    g4_error(
        guarded(
            &p,
            run(&a.iter().map(String::as_str).collect::<Vec<_>>(), b""),
        )
        .await
        .unwrap(),
        2,
        "invalid-policy",
    );
    fs::set_permissions(&j.old.path, fs::Permissions::from_mode(0o700)).unwrap();
    j.show("scheduled", "unrequested", Value::Null, vec![], Value::Null)
        .await;
}

fn g4_error(out: Output, exit: i32, code: &str) {
    assert_eq!(
        out.stderr,
        format!("applecider-cli: schedule {code}\n").as_bytes()
    );
    error(out, exit, code);
}
#[tokio::test]
async fn control_legacy_signed_delivery_and_no_repeat() {
    let p = peers(1).await;
    let j = Job::new(0, u64::MAX, &[p[0].url.clone()]).await;
    let mut child = j.start(&p[0].url);
    let mut s = p[0].receipt(&mut child).await;
    ack(&mut s, true, "positive control").await;
    result(
        finish(child).await,
        &p[0].url,
        "accepted",
        Some("positive control"),
    );
    teardown(s).await;
    let a = attempt(&p[0].url, "accepted", Some("positive control"));
    j.rerun_refused(&p[0].url, a.clone()).await;
    j.cancel_refused(a).await;
    p[0].no_contact().await;
    let addr = p[0].listener.local_addr().unwrap();
    drop(p);
    assert!(
        TcpStream::connect(addr).await.is_err(),
        "owned listener must close"
    );
}

#[tokio::test]
async fn control_owned_pipe_backpressure_is_observed() {
    let (read, write) = std::io::pipe().unwrap();
    let mut sender = tokio::net::unix::pipe::Sender::from_owned_fd(write.into()).unwrap();
    sender.writable().await.unwrap();
    let mut total = 0;
    loop {
        match sender.try_write(&[b'x'; 4096]) {
            Ok(n) => {
                assert!(n > 0);
                total += n;
                assert!(total <= 4 * 1024 * 1024, "fixture pipe budget exceeded");
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("owned pipe write: {e}"),
        }
    }
    assert!(total > 0, "must observe real writes before full pipe");
    assert!(
        timeout(Duration::from_millis(80), sender.write_all(b"x"))
            .await
            .is_err(),
        "full host pipe must keep write pending"
    );
    drop(read);
    assert_eq!(
        sender.write_all(b"x").await.unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    eprintln!(
        "owned pipe backpressure witnessed after {total} bytes; pending write; reader closed"
    );
}

#[test]
fn control_wire_accounting_after_encoding() {
    // Inert encoding fixture. Padded events are deliberately NOT claimed signed/valid.
    let mut e = event();
    e["content"] = json!("");
    let base = json!(["EVENT", e.clone()]).to_string().len();
    e["content"] = json!("x".repeat(65536 - base));
    let sdk: applecider::Event = serde_json::from_value(e.clone()).unwrap();
    let wire = applecider::relay::ClientMessage::Event(sdk)
        .to_json()
        .unwrap();
    assert_eq!(wire.len(), 65536);
    let token = "a".repeat(64);
    let compact = format!("{}\n", signed(&token, e.clone()));
    assert!(compact.len() < 131072);
    let expanded = compact.replace(&"x".repeat(65536 - base), &"\\u0078".repeat(65536 - base));
    assert_eq!(
        serde_json::from_str::<Value>(&expanded).unwrap(),
        serde_json::from_str::<Value>(&compact).unwrap()
    );
    assert!(expanded.len() > 131072);
    for text in ["\"\\\n\t\u{0000}é🌰", "x"] {
        let mut modified = event();
        modified["content"] = json!(text);
        let sdk: applecider::Event = serde_json::from_value(modified.clone()).unwrap();
        let encoded = applecider::relay::ClientMessage::Event(sdk)
            .to_json()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&encoded).unwrap(),
            json!(["EVENT", modified])
        );
        let remaining = 65536 - encoded.len();
        modified["content"] = json!(format!("{}{}", text, "x".repeat(remaining)));
        let sdk: applecider::Event = serde_json::from_value(modified.clone()).unwrap();
        assert_eq!(
            applecider::relay::ClientMessage::Event(sdk)
                .to_json()
                .unwrap()
                .len(),
            65536
        );
        let mut d = modified.clone();
        d.as_object_mut().unwrap().remove("id");
        d.as_object_mut().unwrap().remove("sig");
        assert!(d.to_string().len() <= 65536);
        let urls: Vec<_> = (1..=8)
            .map(|i| format!("ws://[::1]:{}/", 65535 - i))
            .collect();
        let request = json!({"type":"sign-request","version":1,"correlation":token,"mode":"sign-later","id":modified["id"],"pubkey":modified["pubkey"],"draft":d,"due":0,"expires":u64::MAX,"relays":urls});
        assert!(format!("{request}\n").len() <= 131072);
        assert!(format!("{}\n", signed(&token, modified)).len() <= 131072);
    }
}

#[tokio::test]
async fn g4_reply_wire_exact_cap_accepts_trailing_whitespace() {
    let p = peers(1).await;
    let j = Intent::new(&p, 0, u64::MAX).await;
    let token = correlation();
    let mut h = j.start(&token, 3000);
    assert_eq!(guarded(&p, h.request()).await.unwrap(), j.request(&token));
    let mut bytes = response(&token);
    bytes.resize(131072, b' ');
    guarded(&p, h.write(&bytes, true)).await.unwrap();
    let mut socket = p[0].receipt(&mut h.child).await;
    ack(&mut socket, true, "wire cap").await;
    let out = guarded(&p, h.finish()).await.unwrap();
    let attempts = vec![attempt(&p[0].url, "accepted", Some("wire cap"))];
    assert_eq!(
        row(out, 0),
        json!({"type":"schedule","action":"run","mode":"sign-later","state":"attempted","id":event()["id"],"attempts":attempts,"error":null})
    );
    guarded(&p, teardown(socket)).await.unwrap();
    j.consumed(&p, "signed", event(), attempts, Value::Null)
        .await;
}
