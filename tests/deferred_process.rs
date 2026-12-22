#![cfg(target_os = "linux")]
#[path = "../src/process_test.rs"]
mod process_test;
use futures::{SinkExt, StreamExt};
use process_test::GuardedSpawn;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::Stdio,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt},
    net::TcpListener,
    process::{Child, Command},
};
fn event() -> Value {
    serde_json::from_str::<Value>(include_str!("../dev/publish.pinned.json")).unwrap()["fixtures"]
        [0]
    .clone()
}
fn command(args: &[String]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kili"));
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}
async fn write_input(child: &mut Child, bytes: &[u8]) -> std::io::Result<()> {
    let mut input = child.stdin.take().unwrap();
    match tokio::time::timeout(Duration::from_secs(4), input.write_all(bytes)).await {
        Ok(result) => result,
        Err(_) => {
            tokio::time::timeout(Duration::from_secs(4), child.kill())
                .await
                .expect("reap stalled child")?;
            Err(std::io::ErrorKind::TimedOut.into())
        }
    }
}

async fn sign_response(child: &mut Child) {
    let response = json!({"type":"sign-response","version":1,"correlation":"a".repeat(64),
        "status":"signed","event":event()});
    write_input(child, format!("{response}\n").as_bytes())
        .await
        .unwrap();
}

async fn finish(child: Child) -> std::process::Output {
    tokio::time::timeout(Duration::from_secs(4), child.wait_with_output())
        .await
        .unwrap()
        .unwrap()
}
struct Job {
    root: PathBuf,
    path: String,
    url: String,
}
impl Job {
    async fn new(peer: &TcpListener) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "g4-output-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let path = root.join("job").to_str().unwrap().to_owned();
        let url = format!("ws://{}/", peer.local_addr().unwrap());
        let job = Self { root, path, url };
        job.create(None).await;
        job
    }
    async fn create(&self, content: Option<String>) {
        let (mut child, startup) = command(
            &[
                "schedule",
                "create",
                "--mode",
                "sign-later",
                "--job",
                &self.path,
                "--due",
                "0",
                "--expires",
                &u64::MAX.to_string(),
                &self.url,
            ]
            .map(str::to_owned),
        )
        .guarded_spawn()
        .await
        .unwrap();
        let mut draft = event();
        draft.as_object_mut().unwrap().remove("id");
        draft.as_object_mut().unwrap().remove("sig");
        if let Some(content) = content {
            draft["content"] = json!(content);
        }
        write_input(&mut child, draft.to_string().as_bytes())
            .await
            .unwrap();
        assert!(finish(child).await.status.success());
        drop(startup);
    }
    fn args(&self) -> Vec<String> {
        vec![
            "schedule".into(),
            "run".into(),
            "--mode".into(),
            "sign-later".into(),
            "--job".into(),
            self.path.clone(),
            "--allow-id".into(),
            event()["id"].as_str().unwrap().into(),
            "--allow-pubkey".into(),
            event()["pubkey"].as_str().unwrap().into(),
            "--correlation".into(),
            "a".repeat(64),
            "--signer-stdio".into(),
            "--signer-timeout-ms".into(),
            "1000".into(),
            "--timeout-ms".into(),
            "300".into(),
            self.url.clone(),
        ]
    }
    async fn row(&self, action: &str, exit: i32) -> Value {
        let args = if action == "run" {
            self.args()
        } else {
            vec![
                "schedule".into(),
                action.into(),
                "--job".into(),
                self.path.clone(),
            ]
        };
        let (mut child, startup) = command(&args).guarded_spawn().await.unwrap();
        drop(child.stdin.take());
        let out = finish(child).await;
        drop(startup);
        assert_eq!(out.status.code(), Some(exit));
        assert!(
            !out.stdout
                .windows(b"sign-request".len())
                .any(|w| w == b"sign-request"),
            "forbidden repeated sign-request: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    async fn no_repeat(&self) {
        for action in ["run", "cancel"] {
            assert_eq!(self.row(action, 1).await["error"], "already-consumed");
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}
async fn no_contact(peer: &TcpListener) {
    assert!(
        tokio::time::timeout(Duration::from_millis(30), peer.accept())
            .await
            .is_err()
    );
}
async fn accepted(peer: &TcpListener) {
    let (stream, _) = peer.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    let message = ws.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap(),
        json!(["EVENT", event()])
    );
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        json!(["OK", event()["id"], true, "saved"])
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    while let Some(message) = ws.next().await {
        if message.unwrap().is_close() {
            break;
        }
    }
}
#[tokio::test]
async fn broken_request_pipe_consumes_without_terminal_record_or_contact() {
    let peer = process_test::bind_peer().await;
    let job = Job::new(&peer).await;
    let (read, write) = std::io::pipe().unwrap();
    drop(read);
    let mut cmd = command(&job.args());
    cmd.stdout(write);
    let (mut child, startup) = cmd.guarded_spawn().await.unwrap();
    drop(cmd);
    drop(child.stdin.take());
    let out = finish(child).await;
    assert_eq!(out.status.code(), Some(1));
    drop(startup);
    assert_eq!(out.stderr, b"kili: schedule storage-failed\n");
    let row = job.row("show", 0).await;
    assert_eq!(row["state"], "consumed");
    assert_eq!(row["signer"], "failed");
    assert_eq!(row["signer_error"], "storage-failed");
    assert_eq!(row["attempts"], json!([]));
    job.no_repeat().await;
    no_contact(&peer).await;
    retire_peer(peer).await;
}
#[tokio::test]
async fn failed_final_pipe_after_send_preserves_signed_event_and_accepted_outcome() {
    let peer = process_test::bind_peer().await;
    let job = Job::new(&peer).await;
    let (mut child, startup) = command(&job.args()).guarded_spawn().await.unwrap();
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    tokio::select! {_ = peer.accept()=>panic!("early contact"),n=bounded_read(stdout.read_line(&mut line))=>{assert!(n.unwrap()>0);}}
    let request: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(request["type"], "sign-request");
    assert_eq!(request["id"], event()["id"]);
    drop(startup);
    drop(stdout);
    sign_response(&mut child).await;
    let (out, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(finish(child), accepted(&peer))
    })
    .await
    .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let row = job.row("show", 0).await;
    assert_eq!(row["event"], event());
    assert_eq!(row["signer"], "signed");
    assert_eq!(
        row["attempts"],
        json!([{"relay":job.url,"outcome":"accepted","message":"saved"}])
    );
    job.no_repeat().await;
    no_contact(&peer).await;
    retire_peer(peer).await;
}

#[tokio::test]
async fn deferred_job_rejects_stored_public_destination_before_signing() {
    let peer = process_test::bind_peer().await;
    let job = Job::new(&peer).await;
    let path = job.root.join("job/state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state[3] = json!(["wss://first.example.org/"]);
    let bytes = serde_json::to_vec(&state).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        job.row("run", 1).await,
        json!({"type":"schedule","action":"run","error":"invalid-job"})
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    no_contact(&peer).await;
    retire_peer(peer).await;
}

#[tokio::test]
async fn deferred_attempts_require_messages_only_for_relay_acknowledgements() {
    let peer = process_test::bind_peer().await;
    let job = Job::new(&peer).await;
    let path = job.root.join("job/state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(state[0], 4);
    state[4] = json!("attempted");
    state[7] = json!("signed");
    state[10] = event();

    for (outcome, message, valid) in [
        ("accepted", json!(""), true),
        ("rejected", json!("blocked"), true),
        ("unknown", Value::Null, true),
        ("unsent", Value::Null, true),
        ("accepted", Value::Null, false),
        ("rejected", Value::Null, false),
        ("unknown", json!(""), false),
        ("unsent", json!("blocked"), false),
    ] {
        state[9] = json!([[outcome, message]]);
        let bytes = serde_json::to_vec(&state).unwrap();
        fs::write(&path, &bytes).unwrap();
        if valid {
            let row = job.row("show", 0).await;
            assert_eq!(row["event"], event());
            assert_eq!(
                row["attempts"],
                json!([{"relay":job.url,"outcome":outcome,"message":message}])
            );
            job.no_repeat().await;
        } else {
            for action in ["show", "run", "cancel"] {
                assert_eq!(
                    job.row(action, 1).await,
                    json!({"type":"schedule","action":action,"error":"invalid-job"}),
                    "{outcome} {message}"
                );
            }
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    no_contact(&peer).await;
    retire_peer(peer).await;
}

#[tokio::test]
async fn blocked_final_pipe_after_send_exits_and_preserves_outcome() {
    use std::os::fd::AsFd;
    use tokio::io::AsyncReadExt;
    let peer = process_test::bind_peer().await;
    let job = Job::new(&peer).await;
    let (read, write) = std::io::pipe().unwrap();
    let padding =
        tokio::net::unix::pipe::Sender::from_owned_fd(write.as_fd().try_clone_to_owned().unwrap())
            .unwrap();
    let mut cmd = command(&job.args());
    cmd.stdout(write);
    let (mut child, startup) = cmd.guarded_spawn().await.unwrap();
    drop(cmd);
    let reader = tokio::net::unix::pipe::Receiver::from_owned_fd(read.into()).unwrap();
    let mut reader = tokio::io::BufReader::new(reader);
    let mut request = String::new();
    bounded_read(reader.read_line(&mut request)).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&request).unwrap()["type"],
        "sign-request"
    );
    drop(startup);
    padding.writable().await.unwrap();
    let mut filled = 0;
    loop {
        match padding.try_write(&[b'p'; 4096]) {
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("{e}"),
        }
    }
    assert!(filled > 0);
    sign_response(&mut child).await;
    let (out, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(finish(child), accepted(&peer))
    })
    .await
    .unwrap();
    assert_eq!(out.status.code(), Some(1));
    drop(padding);
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), reader.read_to_end(&mut bytes))
        .await
        .expect("owned output EOF deadline")
        .unwrap();
    assert_eq!(
        bytes,
        vec![b'p'; filled],
        "blocked output must not invent a terminal result"
    );
    assert_eq!(
        job.row("show", 0).await["attempts"][0]["outcome"],
        "accepted"
    );
    job.no_repeat().await;
    no_contact(&peer).await;
    retire_peer(peer).await;
}

#[tokio::test]
async fn partial_request_timeout_closes_stdout_without_terminal_append() {
    use tokio::io::AsyncReadExt;
    let peer = process_test::bind_peer().await;
    let mut job = Job::new(&peer).await;
    job.path = job.root.join("partial-job").to_str().unwrap().into();
    job.create(Some("x".repeat(8192))).await;
    let scheduled = job.row("show", 0).await;
    let mut args = job.args();
    let id = args.iter().position(|a| a == "--allow-id").unwrap() + 1;
    args[id] = scheduled["id"].as_str().unwrap().into();
    let budget = args
        .iter()
        .position(|a| a == "--signer-timeout-ms")
        .unwrap()
        + 1;
    args[budget] = "250".into();
    // Trusted test host reduces its own child's output pipe before exec.
    // No helper remains, no signer starts, no product fault option exists.
    let mut cmd = Command::new("python3");
    cmd.args(["-B","-c","import fcntl,os,sys; assert fcntl.fcntl(1,fcntl.F_SETPIPE_SZ,4096)==4096; os.execv(sys.argv[1],sys.argv[1:])",env!("CARGO_BIN_EXE_kili")]).args(&args)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let (mut child, startup) = cmd.guarded_spawn().await.unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let input = child.stdin.take().unwrap();
    let mut first = [0; 1];
    tokio::select! {_ = peer.accept()=>panic!("contact during partial request"),n=bounded_read(stdout.read_exact(&mut first))=>{n.unwrap();}}
    drop(startup);
    let out = tokio::select! {_ = peer.accept()=>panic!("contact during blocked request"),out=finish(child)=>out};
    drop(input);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, b"kili: schedule signer-timeout\n");
    let mut bytes = first.to_vec();
    tokio::time::timeout(Duration::from_secs(2), stdout.read_to_end(&mut bytes))
        .await
        .expect("owned output EOF deadline")
        .unwrap();
    assert!(bytes.len() > 1 && bytes.len() <= 4097);
    assert!(
        !bytes.contains(&b'\n'),
        "partial record must not gain terminal JSONL"
    );
    assert!(serde_json::from_slice::<Value>(&bytes).is_err());
    let row = job.row("show", 0).await;
    assert_eq!(row["state"], "consumed");
    assert_eq!(row["signer"], "failed");
    assert_eq!(row["signer_error"], "signer-timeout");
    assert_eq!(row["event"], Value::Null);
    assert_eq!(row["attempts"], json!([]));
    job.no_repeat().await;
    no_contact(&peer).await;
    retire_peer(peer).await;
}

async fn retire_peer(peer: TcpListener) {
    process_test::retire_peers(vec![peer]).await;
}
#[tokio::test]
async fn integration_start_and_listener_retirement_use_shared_owner() {
    let peer = process_test::bind_peer().await;
    let mut cmd = command(&["--help".into()]);
    let (started, start_observed) = process_test::probe_start(cmd.guarded_spawn()).await;
    let (child, startup) = started.unwrap();
    assert!(finish(child).await.status.success());
    drop(startup);
    let (output, output_observed) =
        process_test::probe_start(command(&["--help".into()]).guarded_output()).await;
    assert!(output.unwrap().status.success());
    assert!(
        output_observed,
        "integration output bypassed shared FD owner"
    );
    let ((), retire_observed) = process_test::probe_retirement(retire_peer(peer)).await;
    assert!(
        start_observed,
        "integration child start bypassed shared FD owner"
    );
    assert!(
        retire_observed,
        "integration listener retirement bypassed shared FD owner"
    );
}

async fn bounded_read<T>(
    read: impl std::future::Future<Output = std::io::Result<T>>,
) -> std::io::Result<T> {
    tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .expect("owned output read deadline")
}

#[tokio::test]
#[should_panic(expected = "queued late contact")]
async fn integration_detects_contact_while_retirement_queued() {
    let peer = process_test::bind_peer().await;
    process_test::contact_while_queued(peer.local_addr().unwrap(), retire_peer(peer)).await;
}

#[tokio::test]
async fn stalled_input_reaps_child_and_releases_startup() {
    use futures::FutureExt;
    use std::os::unix::process::ExitStatusExt;
    use tokio::io::AsyncReadExt;
    use tokio::time::{advance, pause, resume, timeout};

    let stalled = r#"
import fcntl, os, time
capacity = fcntl.fcntl(0, fcntl.F_GETPIPE_SZ)
os.write(1, capacity.to_bytes(4, "big"))
time.sleep(12)
"#;
    let (mut child, startup) = Command::new("python3")
        .args(["-B", "-c", stalled])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .guarded_spawn()
        .await
        .unwrap();
    let capacity = bounded_read(child.stdout.take().unwrap().read_u32())
        .await
        .unwrap();
    let bytes = vec![0; capacity as usize + 1];
    let mut retirement = Box::pin(process_test::retire(|| ()));
    assert!(retirement.as_mut().now_or_never().is_none());
    {
        let mut write = std::pin::pin!(write_input(&mut child, &bytes));
        pause();
        assert!(write.as_mut().now_or_never().is_none());
        advance(Duration::from_secs(4)).await;
        resume();
        let error = timeout(Duration::from_secs(2), write)
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }
    assert!(child.id().is_none(), "stalled child still owned");
    assert_eq!(child.try_wait().unwrap().unwrap().signal(), Some(9));
    drop(startup);
    timeout(Duration::from_secs(4), retirement).await.unwrap();
}
