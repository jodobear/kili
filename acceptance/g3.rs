// Additive G3 cases; frozen G2 helpers/expectations above remain unchanged.
use super::*;
use futures::{FutureExt, stream::FuturesUnordered};
use std::future::Future;

// All accept futures polled before operation. Any early contact latches Err.
// Final queue poll closes cancellation gap before explicit ACK-release boundary.
async fn guarded<T>(later: &[Peer], operation: impl Future<Output = T>) -> Result<T, &'static str> {
    let mut accepts: FuturesUnordered<_> = later.iter().map(|p| p.listener.accept()).collect();
    if later.is_empty() {
        return Ok(operation.await);
    }
    tokio::pin!(operation);
    tokio::select! {
        biased;
        contact = accepts.next() => { contact.expect("active guard").expect("guard accept"); Err("early-contact") }
        value = &mut operation => {
            if let Some(Some(contact)) = accepts.next().now_or_never() {
                contact.expect("final guard accept");
                Err("early-contact")
            } else { Ok(value) }
        }
    }
}
async fn receipt(peers: &[Peer], index: usize, child: &mut Child) -> WebSocketStream<TcpStream> {
    guarded(&peers[index + 1..], peers[index].receipt(child))
        .await
        .expect("later peer contacted before release")
}

fn grant<'a>(job: &'a Job, id: &'a str, urls: &'a [String]) -> Vec<&'a str> {
    let mut args = vec![
        "schedule",
        "run",
        "--job",
        &job.path,
        "--allow-id",
        id,
        "--timeout-ms",
        "3000",
    ];
    args.extend(urls.iter().map(String::as_str));
    args
}
fn start(job: &Job, urls: &[String]) -> Child {
    let id = event()["id"].as_str().unwrap().to_owned();
    let mut child = command(&grant(job, &id, urls)).spawn().unwrap();
    drop(child.stdin.take());
    child
}
async fn peers(count: usize) -> Vec<Peer> {
    let mut result = Vec::new();
    for _ in 0..count {
        result.push(Peer::new().await);
    }
    result
}
fn urls(peers: &[Peer]) -> Vec<String> {
    peers.iter().map(|p| p.url.clone()).collect()
}
async fn no_contacts(peers: &[Peer]) {
    for peer in peers {
        peer.no_contact().await;
    }
}
fn machine_row(out: Output, exit: i32) -> Value {
    let raw = std::str::from_utf8(&out.stdout).expect("UTF-8 JSONL");
    assert!(
        raw.chars().all(|c| !c.is_control() || c == '\n'),
        "ACK control characters must be JSON escaped"
    );
    assert_eq!(out.status.code(), Some(exit));
    assert!(!out.stderr.contains(&27));
    assert!(out.stdout.len() <= 4 * 1024 * 1024 && out.stderr.len() <= 65536);
    assert!(raw.ends_with('\n'));
    assert_eq!(raw.lines().count(), 1);
    serde_json::from_str(raw.trim_end()).unwrap()
}
async fn show(job: &Job, attempts: &[Value]) {
    assert_eq!(
        machine_row(run(&["schedule", "show", "--job", &job.path], b"").await, 0),
        json!({"type":"schedule", "action":"show", "state":"attempted", "id":event()["id"], "due":job.due, "expires":job.expires, "relays":job.urls, "event":event(), "attempts":attempts, "error":null})
    );
}
fn outcome(out: Output, attempts: &[Value]) {
    let accepted = attempts.iter().all(|a| a["outcome"] == "accepted");
    assert_eq!(
        machine_row(out, if accepted { 0 } else { 1 }),
        json!({"type":"schedule", "action":"run", "state":"attempted", "id":event()["id"], "attempts":attempts, "error":null})
    );
}
async fn immutable(job: &Job, peers: &[Peer], attempts: &[Value]) {
    show(job, attempts).await;
    for _ in 0..2 {
        assert_eq!(
            row(
                run(&["schedule", "cancel", "--job", &job.path], b"").await,
                1
            ),
            json!({"type":"schedule", "action":"cancel", "error":"already-attempted"})
        );
        show(job, attempts).await;
        no_contacts(peers).await;
        let id = event()["id"].as_str().unwrap().to_owned();
        error(
            run(&grant(job, &id, &job.urls), b"").await,
            1,
            "already-attempted",
        );
        show(job, attempts).await;
        no_contacts(peers).await;
    }
}
async fn deny(peer: &Peer, child: &mut Child, later: &[Peer]) {
    let mut socket = guarded(later, async {
        let mut socket = peer.socket(child).await;
        timeout(Duration::from_secs(2), async {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
                assert!(request.len() <= 8192);
            }
            assert!(request.starts_with(b"GET / HTTP/1.1\r\n"));
        })
        .await
        .unwrap();
        socket
    })
    .await
    .expect("early contact before denial release");
    timeout(Duration::from_secs(2), async {
        socket
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        socket.shutdown().await.unwrap();
        let mut tail = Vec::new();
        socket.read_to_end(&mut tail).await.unwrap();
        assert!(tail.is_empty(), "denied peer must receive no EVENT bytes");
    })
    .await
    .expect("denial cleanup deadline");
}

#[tokio::test]
async fn complete_grant_mixed_four_outcomes_persist_in_order() {
    let peers = peers(4).await;
    let job = Job::new(0, u64::MAX, &urls(&peers)).await;
    let mut child = start(&job, &job.urls);
    let mut sockets = Vec::new();
    let messages = [
        "accepted_\u{1b}\n\\literal\u{7f}é",
        "rejected_\u{85}\t\\literal",
    ];
    let mut expected = Vec::new();
    for i in 0..3 {
        let mut socket = receipt(&peers, i, &mut child).await;
        if i < 2 {
            ack(&mut socket, i == 0, messages[i]).await;
            expected.push(attempt(
                &peers[i].url,
                if i == 0 { "accepted" } else { "rejected" },
                Some(messages[i]),
            ));
        } else {
            socket.close(None).await.unwrap();
            expected.push(attempt(&peers[i].url, "unknown", None));
        }
        sockets.push(socket);
    }
    deny(&peers[3], &mut child, &[]).await;
    expected.push(attempt(&peers[3].url, "unsent", None));
    let out = finish(child).await;
    show(&job, &expected).await;
    outcome(out, &expected);
    for socket in sockets {
        teardown(socket).await;
    }
    no_contacts(&peers).await;
    immutable(&job, &peers, &expected).await;
}

async fn eight_accepted(message: &str) {
    let peers = peers(8).await;
    let job = Job::new(0, u64::MAX, &urls(&peers)).await;
    let canonical_grant: Vec<_> = peers
        .iter()
        .map(|p| {
            format!(
                "ws://127.0.0.1:0{}/",
                p.listener.local_addr().unwrap().port()
            )
        })
        .collect();
    let mut child = start(&job, &canonical_grant);
    let mut sockets = Vec::new();
    let mut expected = Vec::new();
    for i in 0..peers.len() {
        let mut socket = receipt(&peers, i, &mut child).await;
        ack(&mut socket, true, message).await;
        expected.push(attempt(&peers[i].url, "accepted", Some(message)));
        sockets.push(socket);
    }
    let out = finish(child).await;
    show(&job, &expected).await;
    outcome(out, &expected);
    for socket in sockets {
        teardown(socket).await;
    }
    immutable(&job, &peers, &expected).await;
}

async fn bad_grant(case: &str) {
    let peers = peers(4).await;
    let stored = urls(&peers[..3]);
    let job = Job::new(0, u64::MAX, &stored).await;
    let mut supplied = stored.clone();
    let mut id = event()["id"].as_str().unwrap().to_owned();
    let code = match case {
        "incomplete" => {
            supplied.pop();
            "invalid-policy"
        }
        "excess" => {
            supplied.push(peers[3].url.clone());
            "invalid-policy"
        }
        "order" => {
            supplied.swap(0, 1);
            "permission-denied"
        }
        "destination" => {
            supplied[2] = peers[3].url.clone();
            "permission-denied"
        }
        "duplicate" => {
            supplied[2] = format!(
                "ws://127.0.0.1:0{}/",
                peers[0].listener.local_addr().unwrap().port()
            );
            "invalid-policy"
        }
        "id" => {
            id = "0".repeat(64);
            "permission-denied"
        }
        _ => unreachable!(),
    };
    let out = run(&grant(&job, &id, &supplied), b"").await;
    no_contacts(&peers).await;
    job.show("scheduled", None).await;
    error(out, 2, code);
}
#[tokio::test]
async fn incomplete_multi_grant_preserves_legacy_refusal() {
    bad_grant("incomplete").await;
}
#[tokio::test]
async fn wrong_order_has_zero_contact() {
    bad_grant("order").await;
}
#[tokio::test]
async fn wrong_destination_has_zero_contact() {
    bad_grant("destination").await;
}
#[tokio::test]
async fn duplicate_canonical_destination_has_zero_contact() {
    bad_grant("duplicate").await;
}
#[tokio::test]
async fn wrong_id_complete_grant_has_zero_contact() {
    bad_grant("id").await;
}

#[tokio::test]
async fn crash_on_second_keeps_first_saved_and_third_unstarted() {
    let peers = peers(3).await;
    let job = Job::new(0, u64::MAX, &urls(&peers)).await;
    let mut child = start(&job, &job.urls);
    let mut first = receipt(&peers, 0, &mut child).await;
    ack(&mut first, true, "first-saved").await;
    let second = receipt(&peers, 1, &mut child).await;
    peers[2].no_contact().await;
    child.start_kill().unwrap();
    assert!(
        !timeout(Duration::from_secs(3), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    let expected = vec![
        attempt(&peers[0].url, "accepted", Some("first-saved")),
        attempt(&peers[1].url, "unknown", None),
        attempt(&peers[2].url, "unstarted", None),
    ];
    show(&job, &expected).await;
    teardown(first).await;
    teardown(second).await;
    no_contacts(&peers).await;
    immutable(&job, &peers, &expected).await;
}

#[tokio::test]
async fn multi_owner_contention_never_sends_twice_or_cancels_owner() {
    let peers = peers(2).await;
    let job = Job::new(0, u64::MAX, &urls(&peers)).await;
    let mut child = start(&job, &job.urls);
    let mut first = receipt(&peers, 0, &mut child).await;
    guarded(&peers[1..], async {
        let id = event()["id"].as_str().unwrap().to_owned();
        let contender = timeout(
            Duration::from_millis(750),
            run(&grant(&job, &id, &job.urls), b""),
        )
        .await
        .expect("contender must fail nonblocking");
        error(contender, 1, "storage-failed");
        let cancel = timeout(
            Duration::from_millis(750),
            run(&["schedule", "cancel", "--job", &job.path], b""),
        )
        .await
        .expect("cancel must fail nonblocking");
        assert_eq!(
            row(cancel, 1),
            json!({"type":"schedule", "action":"cancel", "error":"storage-failed"})
        );
        assert!(child.try_wait().unwrap().is_none());
        no_contacts(&peers).await;
    })
    .await
    .expect("early later contact during contention");
    ack(&mut first, true, "one").await;
    let mut second = receipt(&peers, 1, &mut child).await;
    contenders(&job, &peers, &mut child).await;
    ack(&mut second, true, "two").await;
    let expected = vec![
        attempt(&peers[0].url, "accepted", Some("one")),
        attempt(&peers[1].url, "accepted", Some("two")),
    ];
    let out = finish(child).await;
    show(&job, &expected).await;
    outcome(out, &expected);
    teardown(first).await;
    teardown(second).await;
    immutable(&job, &peers, &expected).await;
}

async fn contenders(job: &Job, peers: &[Peer], child: &mut Child) {
    let id = event()["id"].as_str().unwrap().to_owned();
    let out = timeout(
        Duration::from_millis(750),
        run(&grant(job, &id, &job.urls), b""),
    )
    .await
    .expect("nonblocking second-peer run");
    error(out, 1, "storage-failed");
    for action in ["show", "cancel"] {
        let out = timeout(
            Duration::from_millis(750),
            run(&["schedule", action, "--job", &job.path], b""),
        )
        .await
        .expect("nonblocking second-peer control");
        assert_eq!(
            row(out, 1),
            json!({"type":"schedule", "action":action, "error":"storage-failed"})
        );
    }
    assert!(child.try_wait().unwrap().is_none());
    no_contacts(peers).await;
}
#[tokio::test]
async fn excess_complete_grant_has_zero_contact() {
    bad_grant("excess").await;
}

#[tokio::test]
async fn guards_catch_delayed_early_contact_while_other_listener_idle() {
    let peers = peers(3).await;
    let (ready, released) = tokio::sync::oneshot::channel();
    let watched = guarded(&peers, async {
        ready.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    let delayed = async {
        released.await.unwrap();
        // Queue peer 2 after all guards are armed; peer 1 stays idle.
        TcpStream::connect(peers[1].listener.local_addr().unwrap())
            .await
            .unwrap()
    };
    let (result, socket) = timeout(Duration::from_secs(2), async {
        tokio::join!(watched, delayed)
    })
    .await
    .unwrap();
    assert_eq!(result, Err("early-contact"));
    drop(socket);
}
#[tokio::test]
async fn guards_allow_release_without_contact() {
    let peers = peers(3).await;
    assert_eq!(guarded(&peers, async { 7 }).await, Ok(7));
    no_contacts(&peers).await;
}

#[tokio::test]
async fn unsent_then_accepted_continues_once() {
    let peers = peers(2).await;
    let job = Job::new(0, u64::MAX, &urls(&peers)).await;
    let mut child = start(&job, &job.urls);
    deny(&peers[0], &mut child, &peers[1..]).await;
    let mut second = receipt(&peers, 1, &mut child).await;
    ack(&mut second, true, "after-unsent").await;
    let out = finish(child).await;
    let expected = vec![
        attempt(&peers[0].url, "unsent", None),
        attempt(&peers[1].url, "accepted", Some("after-unsent")),
    ];
    show(&job, &expected).await;
    outcome(out, &expected);
    teardown(second).await;
    immutable(&job, &peers, &expected).await;
}

async fn interrupted_at(index: usize) {
    let peers = peers(3).await;
    let job = Job::new(0, u64::MAX, &urls(&peers)).await;
    let id = event()["id"].as_str().unwrap().to_owned();
    let mut args = grant(&job, &id, &job.urls);
    args[7] = "60000";
    let mut child = command(&args).spawn().unwrap();
    drop(child.stdin.take());
    let mut sockets = Vec::new();
    let mut expected = Vec::new();
    for i in 0..=index {
        let mut socket = receipt(&peers, i, &mut child).await;
        if i < index {
            ack(&mut socket, true, "saved-before-stop").await;
            expected.push(attempt(
                &peers[i].url,
                "accepted",
                Some("saved-before-stop"),
            ));
        } else {
            expected.push(attempt(&peers[i].url, "unknown", None));
        }
        sockets.push(socket);
    }
    expected.extend(
        peers[index + 1..]
            .iter()
            .map(|p| attempt(&p.url, "unstarted", None)),
    );
    let out = guarded(&peers[index + 1..], async {
        let pid = child.id().unwrap().to_string();
        assert!(
            timeout(
                Duration::from_secs(1),
                Command::new("kill").args(["-INT", &pid]).status()
            )
            .await
            .unwrap()
            .unwrap()
            .success()
        );
        finish(child).await
    })
    .await
    .expect("SIGINT must not dispatch suffix");
    assert_eq!(
        row(out, 1),
        json!({"type":"schedule", "action":"run", "error":"interrupted"})
    );
    show(&job, &expected).await;
    for socket in sockets {
        teardown(socket).await;
    }
    immutable(&job, &peers, &expected).await;
}
#[tokio::test]
async fn sigint_first_receipt_stops_remaining_peers() {
    interrupted_at(0).await;
}
#[tokio::test]
async fn sigint_second_receipt_keeps_first_stops_third() {
    interrupted_at(1).await;
}

#[tokio::test]
async fn failed_output_keeps_completed_multi_outcomes() {
    let peers = peers(2).await;
    let job = Job::new(0, u64::MAX, &urls(&peers)).await;
    let id = event()["id"].as_str().unwrap().to_owned();
    let mut cmd = command(&grant(&job, &id, &job.urls));
    cmd.stdout(
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap(),
    );
    let mut child = cmd.spawn().unwrap();
    drop(child.stdin.take());
    let mut sockets = Vec::new();
    let mut expected = Vec::new();
    for i in 0..2 {
        let mut socket = receipt(&peers, i, &mut child).await;
        ack(&mut socket, true, "saved").await;
        expected.push(attempt(&peers[i].url, "accepted", Some("saved")));
        sockets.push(socket);
    }
    assert_eq!(finish(child).await.status.code(), Some(1));
    show(&job, &expected).await;
    for socket in sockets {
        teardown(socket).await;
    }
    immutable(&job, &peers, &expected).await;
}

#[tokio::test]
async fn all_eight_accepted_with_complete_canonical_grant() {
    eight_accepted("").await;
}
#[tokio::test]
async fn eight_legal_acks_exceed_old_state_budget_without_truncation() {
    let overhead = json!(["OK", event()["id"], true, ""]).to_string().len();
    let room = 65536 - overhead;
    let mut message = "\u{85}".repeat(room / 2);
    if !room.is_multiple_of(2) {
        message.push('x');
    }
    let ack = json!(["OK", event()["id"], true, message]).to_string();
    assert_eq!(ack.len(), 65536);
    assert!(8 * message.chars().count() * 6 > 524288);
    eight_accepted(&message).await;
}

async fn corrupt_state(payload: &[u8]) {
    let peers = peers(2).await;
    let job = Job::new(0, u64::MAX, &urls(&peers)).await;
    // Existing G1 documented state filename only; no storage decoder/repair.
    fs::write(PathBuf::from(&job.path).join("state.json"), payload).unwrap();
    let id = event()["id"].as_str().unwrap().to_owned();
    let out = run(&grant(&job, &id, &job.urls), b"").await;
    no_contacts(&peers).await;
    error(out, 1, "invalid-job");
    for action in ["show", "cancel"] {
        assert_eq!(
            row(run(&["schedule", action, "--job", &job.path], b"").await, 1),
            json!({"type":"schedule", "action":action, "error":"invalid-job"})
        );
    }
    assert_eq!(
        fs::read(PathBuf::from(&job.path).join("state.json")).unwrap(),
        payload
    );
}
#[tokio::test]
async fn malformed_state_fails_closed_without_contact() {
    corrupt_state(b"{").await;
}
#[tokio::test]
async fn oversized_state_fails_closed_without_contact() {
    corrupt_state(&vec![b' '; 4 * 1024 * 1024 + 1]).await;
}

#[tokio::test]
async fn more_than_eight_grant_has_zero_contact() {
    let peers = peers(9).await;
    let job = Job::new(0, u64::MAX, &urls(&peers[..8])).await;
    let id = event()["id"].as_str().unwrap().to_owned();
    let out = run(&grant(&job, &id, &urls(&peers)), b"").await;
    no_contacts(&peers).await;
    job.show("scheduled", None).await;
    error(out, 2, "invalid-policy");
}
