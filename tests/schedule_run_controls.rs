#![cfg(target_os = "linux")]
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
    process::{Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::TcpListener,
    process::{Child, Command},
    time::timeout,
};
use tokio_tungstenite::{accept_async, tungstenite::Message};
fn event() -> Value {
    serde_json::from_str::<Value>(include_str!("../dev/publish.pinned.json")).unwrap()["fixtures"]
        [0]
    .clone()
}
fn command(args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_applecider-cli"));
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}
async fn finish(child: Child) -> Output {
    timeout(Duration::from_secs(4), child.wait_with_output())
        .await
        .unwrap()
        .unwrap()
}
struct Job {
    root: PathBuf,
    path: String,
    url: String,
    id: String,
}
impl Drop for Job {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}
impl Job {
    async fn new(listener: &TcpListener) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "g2-control-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let job = Self {
            path: root.join("job").to_str().unwrap().into(),
            url: format!("ws://{}/", listener.local_addr().unwrap()),
            root,
            id: event()["id"].as_str().unwrap().into(),
        };
        let mut child = command(&[
            "schedule",
            "create",
            "--job",
            &job.path,
            "--due",
            "0",
            "--expires",
            "18446744073709551615",
            &job.url,
        ])
        .spawn()
        .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(event().to_string().as_bytes())
            .await
            .unwrap();
        drop(stdin);
        assert_eq!(finish(child).await.status.code(), Some(0));
        job
    }
    fn args(&self) -> Vec<&str> {
        vec![
            "schedule",
            "run",
            "--job",
            &self.path,
            "--allow-id",
            &self.id,
            "--timeout-ms",
            "300",
            &self.url,
        ]
    }
    async fn show(&self) -> Value {
        let out = finish(
            command(&["schedule", "show", "--job", &self.path])
                .spawn()
                .unwrap(),
        )
        .await;
        assert_eq!(out.status.code(), Some(0));
        serde_json::from_slice(&out.stdout).unwrap()
    }
}
async fn no_contact(listener: &TcpListener) {
    assert!(
        timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn malformed_run_arguments_never_change_job_or_contact() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let job = Job::new(&listener).await;
    let original = job.show().await;
    for (flag, value, expected) in [
        ("--timeout-ms", "0", "invalid-policy"),
        ("--timeout-ms", "60001", "invalid-policy"),
        ("--timeout-ms", "+1", "invalid-policy"),
        ("--timeout-ms", "18446744073709551616", "invalid-policy"),
        ("--unknown", "1", "invalid-arguments"),
        ("--allow-id", "duplicate", "invalid-arguments"),
        ("--job", "duplicate", "invalid-arguments"),
    ] {
        let mut args = job.args();
        if flag == "--timeout-ms" {
            let index = args.iter().position(|arg| *arg == flag).unwrap();
            args[index + 1] = value;
        } else {
            args.extend([flag, value]);
        }
        let out = finish(command(&args).spawn().unwrap()).await;
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            json!({"type":"schedule","action":"run","error":expected})
        );
        assert_eq!(job.show().await, original);
        no_contact(&listener).await;
    }
}
#[tokio::test]
async fn corrupt_and_nonprivate_state_never_contact_or_repair() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let job = Job::new(&listener).await;
    let path = PathBuf::from(&job.path).join("state.json");
    let original = fs::read(&path).unwrap();
    for corrupt in [true, false] {
        if corrupt {
            fs::write(&path, b"[2,0]").unwrap();
        } else {
            fs::write(&path, &original).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let before = fs::read(&path).unwrap();
        let out = finish(command(&job.args()).spawn().unwrap()).await;
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            json!({"type":"schedule","action":"run","error":"invalid-job"})
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        no_contact(&listener).await;
    }
}
#[tokio::test]
async fn accepted_with_failed_stdout_stays_durable_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let job = Job::new(&listener).await;
    let mut cmd = command(&job.args());
    cmd.stdout(Stdio::from(
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap(),
    ));
    let child = cmd.spawn().unwrap();
    let peer = async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let frame = ws.next().await.unwrap().unwrap();
        assert!(frame.is_text());
        assert_eq!(
            serde_json::from_str::<Value>(frame.to_text().unwrap()).unwrap(),
            json!(["EVENT", event()])
        );
        ws.send(Message::Text(
            json!(["OK", job.id, true, "saved"]).to_string().into(),
        ))
        .await
        .unwrap();
        while let Some(Ok(frame)) = ws.next().await {
            if frame.is_close() {
                break;
            }
        }
    };
    let (out, _) = tokio::join!(finish(child), peer);
    assert_eq!(out.status.code(), Some(1));
    let shown = job.show().await;
    assert_eq!(
        shown["attempt"],
        json!({"relay":job.url,"outcome":"accepted","message":"saved"})
    );
    let again = finish(command(&job.args()).spawn().unwrap()).await;
    assert_eq!(again.status.code(), Some(1));
    assert_eq!(job.show().await, shown);
    no_contact(&listener).await;
}
#[tokio::test]
async fn sigint_after_receipt_saves_unknown_and_retires_transport() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let job = Job::new(&listener).await;
    // Ordinary publication timeout must outlast both shutdown assertions.
    let mut args = job.args();
    let timeout_index = args.iter().position(|arg| *arg == "--timeout-ms").unwrap();
    args[timeout_index + 1] = "60000";
    let child = command(&args).spawn().unwrap();
    let pid = child.id().unwrap();
    let peer = async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let sent: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(sent, json!(["EVENT", event()]));
        assert!(
            std::process::Command::new("kill")
                .args(["-INT", &pid.to_string()])
                .status()
                .unwrap()
                .success()
        );
        timeout(Duration::from_secs(2), async {
            while let Some(Ok(frame)) = ws.next().await {
                if frame.is_close() {
                    break;
                }
            }
        })
        .await
        .unwrap();
    };
    let (out, _) = tokio::join!(finish(child), peer);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        job.show().await["attempt"],
        json!({"relay":job.url,"outcome":"unknown","message":null})
    );
    let again = finish(command(&job.args()).spawn().unwrap()).await;
    assert_eq!(again.status.code(), Some(1));
    no_contact(&listener).await;
}

#[path = "schedule_multi/controls.rs"]
mod multi_controls;
