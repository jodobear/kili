// Test-only coordination for concurrent forks and last-descriptor checks.
// A child can still hold inherited descriptors when spawn returns. Keep its
// shared lease until it produces output or exits. Never start another child
// or request exclusive retirement while holding a startup lease.
use std::{
    cell::Cell,
    future::Future,
    io,
    net::{SocketAddr, TcpStream},
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    process::{Child, Command},
    sync::{RwLock, RwLockReadGuard},
    time::timeout,
};

static DESCRIPTORS: RwLock<()> = RwLock::const_new(());

// A new listener must not reuse a just-closed port before the exclusive
// retirement probe finishes. Share the existing startup/retirement lock.
pub(crate) async fn bind_std_peer() -> std::net::TcpListener {
    let _lease = DESCRIPTORS.read().await;
    std::net::TcpListener::bind("127.0.0.1:0").unwrap()
}

pub(crate) async fn bind_peer() -> TcpListener {
    let peer = bind_std_peer().await;
    peer.set_nonblocking(true).unwrap();
    TcpListener::from_std(peer).unwrap()
}

pub(crate) async fn exclusive() -> tokio::sync::RwLockWriteGuard<'static, ()> {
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
        (contact, index, _) = futures::future::select_all(peers.iter().map(|p| Box::pin(p.accept()))) => {
            let local = peers[index].local_addr();
            panic!("queued late contact at peer {index}: local={local:?}, contact={contact:?}");
        }
        lease = exclusive() => lease,
    };
    for peer in peers {
        close_peer(peer);
    }
    let _ = RETIRE_CHECK.try_with(|check| check());
}

// Test-specific assertions run on the actual retirement path while allocation
// remains excluded. The task-local callback cannot affect sibling tests.
tokio::task_local! {
    static RETIRE_CHECK: Box<dyn Fn()>;
}

// The kernel can queue a connection before Tokio reports readiness.
pub(crate) fn assert_no_pending_contact(peer: &std::net::TcpListener, reason: &str) {
    let addr = peer.local_addr().unwrap();
    match peer.accept() {
        Ok((stream, remote)) => {
            panic!("{reason}: local={addr}, remote={remote}, stream={stream:?}")
        }
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{addr}: {error}"),
    }
}

fn close_peer(peer: TcpListener) {
    let peer = peer.into_std().unwrap();
    let addr = peer.local_addr().unwrap();
    assert_no_pending_contact(&peer, "queued late contact");
    drop(peer);
    assert_refused(addr);
}

fn assert_refused(addr: SocketAddr) {
    let probe = TcpStream::connect_timeout(&addr, Duration::from_secs(1));
    check_probe(addr, probe);
}

fn check_probe(addr: SocketAddr, probe: io::Result<TcpStream>) {
    match probe {
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {}
        Err(error) => panic!("inconclusive retirement probe at {addr}: {error}"),
        Ok(stream) => panic!(
            "listener survived teardown or port reused at {addr}: local={:?}, remote={:?}",
            stream.local_addr(),
            stream.peer_addr()
        ),
    }
}

type Startup = RwLockReadGuard<'static, ()>;

pub(crate) trait GuardedSpawn {
    async fn guarded_spawn(&mut self) -> io::Result<(Child, Startup)>;
    async fn guarded_output(&mut self) -> io::Result<Output>;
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
