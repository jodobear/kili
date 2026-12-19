//! Test-only fork/exec exclusion while asserting last-listener retirement.
//! Concurrent process starts hold shared leases; tests keep running concurrently.
use std::{
    future::Future,
    io,
    process::{ExitStatus, Output, Stdio},
    sync::RwLock,
};
static DESCRIPTORS: RwLock<()> = RwLock::new(());
pub(crate) fn retire<T>(close_and_check: impl FnOnce() -> T) -> T {
    let _lease = DESCRIPTORS.write().unwrap_or_else(|e| e.into_inner());
    observe_retirement();
    close_and_check()
}
pub(crate) trait GuardedSpawn {
    fn guarded_spawn(&mut self) -> io::Result<tokio::process::Child>;
    fn guarded_output(&mut self) -> impl Future<Output = io::Result<Output>>;
    fn guarded_status(&mut self) -> impl Future<Output = io::Result<ExitStatus>>;
}
impl GuardedSpawn for tokio::process::Command {
    fn guarded_spawn(&mut self) -> io::Result<tokio::process::Child> {
        let _lease = DESCRIPTORS.read().unwrap_or_else(|e| e.into_inner());
        observe_start();
        self.spawn()
    }
    async fn guarded_output(&mut self) -> io::Result<Output> {
        self.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .guarded_spawn()?
            .wait_with_output()
            .await
    }
    async fn guarded_status(&mut self) -> io::Result<ExitStatus> {
        self.guarded_spawn()?.wait().await
    }
}

#[test]
fn retained_listener_control_still_detects_open_endpoint() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let retained = listener.try_clone().unwrap();
    let ((), observed) = probe_retirement(|| {
        retire(|| {
            drop(listener);
            assert!(
                std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(1))
                    .is_ok(),
                "retained FD positive control"
            );
            drop(retained);
            assert!(
                std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(1))
                    .is_err()
            );
        })
    });
    assert!(observed, "retirement owner probe not reached");
}

// Scoped probes verify the caller reaches this owner while its lease is held.
// Thread-local state cannot alter another concurrently running test's start.
#[derive(Clone, Copy, PartialEq)]
enum Probe {
    None,
    Start(bool),
    Retire(bool),
}
thread_local! {static PROBE: std::cell::Cell<Probe> = const { std::cell::Cell::new(Probe::None) };}
fn observe_start() {
    PROBE.with(|p| {
        if matches!(p.get(), Probe::Start(_)) {
            assert!(
                matches!(
                    DESCRIPTORS.try_write(),
                    Err(std::sync::TryLockError::WouldBlock)
                ),
                "start lease absent"
            );
            p.set(Probe::Start(true));
        }
    });
}
fn observe_retirement() {
    PROBE.with(|p| {
        if matches!(p.get(), Probe::Retire(_)) {
            assert!(
                matches!(
                    DESCRIPTORS.try_read(),
                    Err(std::sync::TryLockError::WouldBlock)
                ),
                "retirement lease absent"
            );
            p.set(Probe::Retire(true));
        }
    });
}
fn probe<T>(phase: Probe, work: impl FnOnce() -> T) -> (T, bool) {
    let previous = PROBE.with(|p| p.replace(phase));
    struct Reset(Probe);
    impl Drop for Reset {
        fn drop(&mut self) {
            PROBE.with(|p| p.set(self.0));
        }
    }
    let _reset = Reset(previous);
    let value = work();
    let observed = PROBE.with(|p| matches!(p.get(), Probe::Start(true) | Probe::Retire(true)));
    (value, observed)
}
pub(crate) fn probe_start<T>(work: impl FnOnce() -> T) -> (T, bool) {
    probe(Probe::Start(false), work)
}
pub(crate) fn probe_retirement<T>(work: impl FnOnce() -> T) -> (T, bool) {
    probe(Probe::Retire(false), work)
}
#[tokio::test]
async fn guarded_start_owner_probe() {
    let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
    cmd.arg("--list")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let (child, observed) = probe_start(|| cmd.guarded_spawn().unwrap());
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(3), child.wait_with_output())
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
    use futures::FutureExt;
    let mut output = tokio::process::Command::new(std::env::current_exe().unwrap());
    output.arg("--list").kill_on_drop(true);
    let mut future = Box::pin(output.guarded_output());
    let (first, observed) = probe_start(|| future.as_mut().now_or_never());
    let result = if let Some(result) = first {
        result
    } else {
        tokio::time::timeout(std::time::Duration::from_secs(3), future)
            .await
            .unwrap()
    };
    assert!(result.unwrap().status.success());
    assert!(observed, "output start bypassed owner");
    let mut status = tokio::process::Command::new(std::env::current_exe().unwrap());
    status
        .arg("--list")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut future = Box::pin(status.guarded_status());
    let (first, observed) = probe_start(|| future.as_mut().now_or_never());
    let result = if let Some(result) = first {
        result
    } else {
        tokio::time::timeout(std::time::Duration::from_secs(3), future)
            .await
            .unwrap()
    };
    assert!(result.unwrap().success());
    assert!(observed, "status start bypassed owner");
}
