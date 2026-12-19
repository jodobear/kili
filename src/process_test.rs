//! Test-only coordination for concurrent forks and last-descriptor checks.
//! A child can still hold inherited descriptors when spawn returns. Keep its
//! shared lease until it produces output or exits. Never start another child
//! or request exclusive retirement while holding a startup lease.
use std::{
    cell::Cell,
    future::Future,
    io,
    process::{ExitStatus, Output, Stdio},
    time::Duration,
};
use tokio::{
    process::{Child, Command},
    sync::{RwLock, RwLockReadGuard},
    time::timeout,
};

static DESCRIPTORS: RwLock<()> = RwLock::const_new(());

pub(crate) async fn retire<T>(close_and_check: impl FnOnce() -> T) -> T {
    let _lease = DESCRIPTORS.write().await;
    observe(Phase::Retire);
    close_and_check()
}

type Startup = RwLockReadGuard<'static, ()>;

pub(crate) trait GuardedSpawn {
    async fn guarded_spawn(&mut self) -> io::Result<(Child, Startup)>;
    async fn guarded_output(&mut self) -> io::Result<Output>;
    async fn guarded_status(&mut self) -> io::Result<ExitStatus>;
}

async fn start<'a>(
    cmd: &mut Command,
    descriptors: &'a RwLock<()>,
) -> io::Result<(Child, RwLockReadGuard<'a, ()>)> {
    let lease = descriptors.read().await;
    observe(Phase::Start);
    Ok((cmd.spawn()?, lease))
}

impl GuardedSpawn for Command {
    async fn guarded_spawn(&mut self) -> io::Result<(Child, Startup)> {
        start(self, &DESCRIPTORS).await
    }
    async fn guarded_output(&mut self) -> io::Result<Output> {
        self.stdout(Stdio::piped()).stderr(Stdio::piped());
        let (child, _startup) = self.guarded_spawn().await?;
        child.wait_with_output().await
    }
    async fn guarded_status(&mut self) -> io::Result<ExitStatus> {
        let (mut child, _startup) = self.guarded_spawn().await?;
        child.wait().await
    }
}

#[tokio::test]
async fn retained_listener_control_still_detects_open_endpoint() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let retained = listener.try_clone().unwrap();
    let ((), observed) = probe_retirement(retire(|| {
        drop(listener);
        assert!(
            std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok(),
            "retained FD positive control"
        );
        drop(retained);
        assert!(std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err());
    }))
    .await;
    assert!(observed, "retirement owner probe not reached");
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Start,
    Retire,
}

tokio::task_local! {
    static PROBE: Cell<Option<Phase>>;
}
fn observe(phase: Phase) {
    let _ = PROBE.try_with(|probe| {
        match phase {
            Phase::Start => assert!(DESCRIPTORS.try_write().is_err(), "start lease absent"),
            Phase::Retire => assert!(DESCRIPTORS.try_read().is_err(), "retirement lease absent"),
        }
        probe.set(Some(phase));
    });
}

async fn probe<T>(phase: Phase, work: impl Future<Output = T>) -> (T, bool) {
    PROBE
        .scope(Cell::new(None), async {
            let value = work.await;
            (value, PROBE.with(Cell::get) == Some(phase))
        })
        .await
}

pub(crate) async fn probe_start<T>(work: impl Future<Output = T>) -> (T, bool) {
    probe(Phase::Start, work).await
}
pub(crate) async fn probe_retirement<T>(work: impl Future<Output = T>) -> (T, bool) {
    probe(Phase::Retire, work).await
}

#[tokio::test]
async fn guarded_start_owner_probe() {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.arg("--list")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let (started, observed) = probe_start(cmd.guarded_spawn()).await;
    let (child, _startup) = started.unwrap();
    assert!(
        timeout(Duration::from_secs(3), child.wait_with_output())
            .await
            .unwrap()
            .unwrap()
            .status
            .success()
    );
    assert!(observed, "spawn owner probe not reached");
}

#[tokio::test]
async fn guarded_output_and_status_use_same_start_owner() {
    let mut output = Command::new(std::env::current_exe().unwrap());
    output.arg("--list").kill_on_drop(true);
    let (result, observed) = timeout(Duration::from_secs(3), probe_start(output.guarded_output()))
        .await
        .unwrap();
    assert!(result.unwrap().status.success());
    assert!(observed, "output start bypassed owner");
    let mut status = Command::new(std::env::current_exe().unwrap());
    status
        .arg("--list")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let (result, observed) = timeout(Duration::from_secs(3), probe_start(status.guarded_status()))
        .await
        .unwrap();
    assert!(result.unwrap().success());
    assert!(observed, "status start bypassed owner");
}

#[tokio::test]
async fn delayed_child_holds_retirement_until_output() {
    use futures::FutureExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut cmd = Command::new("python3");
    cmd.args([
        "-B",
        "-c",
        "import os; os.write(1, os.read(0, 1)); os.read(0, 1)",
    ]);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    let (mut child, startup) = cmd.guarded_spawn().await.unwrap();
    let mut retirement = Box::pin(retire(|| ()));
    assert!(retirement.as_mut().now_or_never().is_none());
    timeout(Duration::from_secs(3), async {
        child.stdin.as_mut().unwrap().write_all(b"x").await.unwrap();
        assert_eq!(
            child.stdout.as_mut().unwrap().read_u8().await.unwrap(),
            b'x'
        );
        drop(startup);
        retirement.await;
        assert!(child.try_wait().unwrap().is_none());
        drop(child.stdin.take());
        assert!(child.wait().await.unwrap().success());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn concurrent_starts_each_hold_retirement_until_exit() {
    use futures::FutureExt;
    // Protect other tests from both forks. Exercise the same start path on
    // an isolated lock so unrelated writers cannot queue between readers.
    let _batch = DESCRIPTORS.read().await;
    let descriptors = RwLock::new(());
    let command = || {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("--list").stdout(Stdio::null()).kill_on_drop(true);
        cmd
    };
    timeout(Duration::from_secs(3), async {
        let (mut a, first) = start(&mut command(), &descriptors).await.unwrap();
        let (mut b, second) = start(&mut command(), &descriptors).await.unwrap();
        let mut retired = Box::pin(descriptors.write());
        assert!(retired.as_mut().now_or_never().is_none());
        assert!(a.wait().await.unwrap().success());
        drop(first);
        assert!(retired.as_mut().now_or_never().is_none());
        assert!(b.wait().await.unwrap().success());
        drop(second);
        drop(retired.await);
    })
    .await
    .unwrap();
}
