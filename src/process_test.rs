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
    retire(|| {
        drop(listener);
        assert!(
            std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(1)).is_ok(),
            "retained FD positive control"
        );
        drop(retained);
        assert!(
            std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(1)).is_err()
        );
    });
}
#[test]
fn concurrent_spawn_leases_exclude_only_retirement() {
    let (entered, observed) = std::sync::mpsc::channel();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
    let threads = (0..2)
        .map(|_| {
            let entered = entered.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let _lease = DESCRIPTORS.read().unwrap();
                entered.send(()).unwrap();
                barrier.wait();
            })
        })
        .collect::<Vec<_>>();
    for _ in 0..2 {
        observed
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap();
    }
    assert!(matches!(
        DESCRIPTORS.try_write(),
        Err(std::sync::TryLockError::WouldBlock)
    ));
    barrier.wait();
    for thread in threads {
        thread.join().unwrap();
    }
    retire(|| {});
}
