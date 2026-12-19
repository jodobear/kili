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
    net::TcpListener,
    process::{Child, Command},
    sync::{RwLock, RwLockReadGuard},
    time::timeout,
};

static DESCRIPTORS: RwLock<()> = RwLock::const_new(());

async fn exclusive() -> tokio::sync::RwLockWriteGuard<'static, ()> {
    let lease = DESCRIPTORS.write().await;
    observe(Phase::Retire);
    lease
}

pub(crate) async fn retire<T>(close_and_check: impl FnOnce() -> T) -> T {
    let _lease = exclusive().await;
    close_and_check()
}

pub(crate) async fn retire_peers(peers: Vec<TcpListener>) {
    let _lease = tokio::select! {
        biased;
        (_, index, _) = futures::future::select_all(peers.iter().map(|p| Box::pin(p.accept()))) =>
            panic!("queued late contact at peer {index}"),
        lease = exclusive() => lease,
    };
    for peer in peers {
        close_peer(peer);
    }
}

fn close_peer(peer: TcpListener) {
    // The kernel can queue a connection before Tokio reports readiness.
    // Check the nonblocking socket directly, then close without yielding.
    let peer = peer.into_std().unwrap();
    let addr = peer.local_addr().unwrap();
    match peer.accept() {
        Ok(_) => panic!("queued late contact at {addr}"),
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{addr}: {error}"),
    }
    drop(peer);
    assert!(
        std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err(),
        "listener survived teardown at {addr}"
    );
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
        self.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        timeout(Duration::from_secs(3), async {
            let (child, _startup) = self.guarded_spawn().await?;
            child.wait_with_output().await
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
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
    let (result, observed) = probe_start(output.guarded_output()).await;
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

// Poll retirement with a startup lease held. Contact must be reported even
// if the lease stays held until the test deadline.
pub(crate) async fn contact_while_queued(
    addr: std::net::SocketAddr,
    work: impl Future<Output = ()>,
) {
    use futures::FutureExt;
    let _startup = DESCRIPTORS.read().await;
    let mut work = std::pin::pin!(work);
    tokio::time::pause();
    assert!(work.as_mut().now_or_never().is_none());
    // Let the deferred trial's 10 ms quiet check finish.
    tokio::time::advance(Duration::from_millis(11)).await;
    assert!(work.as_mut().now_or_never().is_none());
    assert!(DESCRIPTORS.try_read().is_err(), "retirement never queued");
    tokio::time::resume();
    let _contact = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).unwrap();
    timeout(Duration::from_secs(3), work)
        .await
        .expect("missed contact during retirement");
}

#[tokio::test]
async fn guarded_output_bounds_stalled_recovery() {
    let mut cmd = Command::new("python3");
    cmd.args(["-B", "-c", "import signal; signal.pause()"])
        .kill_on_drop(true);
    // Freeze only after spawn, so unrelated starts cannot consume the
    // virtual deadline and this stalled child cannot block other tests.
    let mut output = std::pin::pin!(cmd.guarded_output());
    let started = std::future::poll_fn(|cx| {
        assert!(output.as_mut().poll(cx).is_pending());
        if PROBE.with(Cell::get) == Some(Phase::Start) {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    });
    timeout(
        Duration::from_secs(3),
        PROBE.scope(Cell::new(None), started),
    )
    .await
    .expect("recovery child never started");
    tokio::time::pause();
    let err = timeout(Duration::from_secs(4), output)
        .await
        .expect("unbounded recovery")
        .unwrap_err();
    tokio::time::resume();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    timeout(Duration::from_secs(3), retire(|| ()))
        .await
        .unwrap();
}

#[tokio::test]
#[should_panic(expected = "queued late contact")]
async fn exclusive_close_checks_kernel_backlog_without_reactor_turn() {
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    retire(|| {
        let _contact = std::net::TcpStream::connect_timeout(
            &peer.local_addr().unwrap(),
            Duration::from_secs(1),
        )
        .unwrap();
        close_peer(peer);
    })
    .await;
}

#[tokio::test]
#[should_panic(expected = "listener survived teardown")]
async fn retirement_rejects_retained_listener() {
    let peer = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    peer.set_nonblocking(true).unwrap();
    let _retained = peer.try_clone().unwrap();
    retire_peers(vec![TcpListener::from_std(peer).unwrap()]).await;
}

#[tokio::test]
async fn quiet_peer_retires_after_startup() {
    use futures::FutureExt;
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = peer.local_addr().unwrap();
    let startup = DESCRIPTORS.read().await;
    let mut work = std::pin::pin!(retire_peers(vec![peer]));
    assert!(work.as_mut().now_or_never().is_none());
    drop(startup);
    timeout(Duration::from_secs(3), work).await.unwrap();
    assert!(std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err());
}
