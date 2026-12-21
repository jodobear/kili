// Shared helper regressions run once, in the binary test target.

#[tokio::test]
async fn retained_listener_control_still_detects_open_endpoint() {
    let listener = bind_std_peer().await;
    let addr = listener.local_addr().unwrap();
    let retained = listener.try_clone().unwrap();
    let ((), observed) = probe_retirement(retire(|| {
        drop(listener);
        assert!(
            std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok(),
            "retained FD positive control"
        );
        drop(retained);
        assert_refused(addr);
    }))
    .await;
    assert!(observed, "retirement owner probe not reached");
}

#[test]
#[should_panic(expected = "inconclusive retirement probe")]
fn retirement_rejects_inconclusive_probe() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 12345));
    check_probe(addr, Err(io::ErrorKind::TimedOut.into()));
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
async fn guarded_output_uses_same_start_owner() {
    let mut output = Command::new(std::env::current_exe().unwrap());
    output.arg("--list").kill_on_drop(true);
    let (result, observed) = probe_start(output.guarded_output()).await;
    assert!(result.unwrap().status.success());
    assert!(observed, "output start bypassed owner");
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
    let peer = bind_peer().await;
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
    let peer = bind_std_peer().await;
    peer.set_nonblocking(true).unwrap();
    let _retained = peer.try_clone().unwrap();
    retire_peers(vec![TcpListener::from_std(peer).unwrap()]).await;
}

#[tokio::test]
async fn quiet_peer_retires_after_startup() {
    use futures::FutureExt;
    let peer = bind_peer().await;
    let addr = peer.local_addr().unwrap();
    let startup = DESCRIPTORS.read().await;
    let checked = std::rc::Rc::new(Cell::new(false));
    let observed = checked.clone();
    let mut work = std::pin::pin!(RETIRE_CHECK.scope(
        Box::new(move || {
            assert!(DESCRIPTORS.try_read().is_err(), "retirement lease absent");
            assert_refused(addr);
            observed.set(true);
        }),
        retire_peers(vec![peer]),
    ));
    assert!(work.as_mut().now_or_never().is_none());
    drop(startup);
    timeout(Duration::from_secs(3), work).await.unwrap();
    assert!(checked.get(), "retirement callback bypassed");
}

#[tokio::test]
async fn listener_allocation_waits_for_retirement_probe() {
    use futures::FutureExt;
    let retirement = exclusive().await;
    let mut allocation = std::pin::pin!(bind_peer());
    assert!(allocation.as_mut().now_or_never().is_none());
    drop(retirement);
    let peer = timeout(Duration::from_secs(3), allocation).await.unwrap();
    retire_peers(vec![peer]).await;
}
