use super::*;
use futures::{SinkExt, StreamExt};
use nostr::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::{oneshot, watch};
use tokio_tungstenite::{accept_async, tungstenite::Message};

fn event() -> Value {
    let keys = Keys::new(SecretKey::from_hex(&format!("{:064x}", 1)).unwrap());
    serde_json::to_value(
        EventBuilder::new(Kind::TextNote, "retirement")
            .custom_created_at(Timestamp::from_secs(10))
            .finalize(&keys)
            .unwrap(),
    )
    .unwrap()
}

// Public SDK seam, no SDK hooks or invented counters. The clock callback gates
// apply after its lease check but before verification/store/report publication.
async fn retirement_case(case: &'static str) {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root_thread = std::thread::current().id();
            let valid = event();
            let mut next = valid.clone();
            if case == "invalid" {
                next["content"] = json!("forged");
            }
            let initial = matches!(case, "invalid" | "duplicate");
            #[cfg(target_os = "linux")]
            let listener = crate::process_test::bind_peer().await;
            #[cfg(not(target_os = "linux"))]
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/", listener.local_addr().unwrap());
            let (send_next, next_ready) = oneshot::channel();
            let peer = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(tcp).await.unwrap();
                let req: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                if case != "timeout" {
                    ws.send(Message::text(json!(["EOSE", req[1]]).to_string()))
                        .await
                        .unwrap();
                }
                if initial {
                    ws.send(Message::text(json!(["EVENT", req[1], valid]).to_string()))
                        .await
                        .unwrap();
                }
                next_ready.await.unwrap();
                ws.send(Message::text(json!(["EVENT", req[1], next]).to_string()))
                    .await
                    .unwrap();
                timeout(Duration::from_secs(3), async {
                    while let Some(frame) = ws.next().await {
                        if matches!(frame, Ok(Message::Close(_)) | Err(_)) {
                            break;
                        }
                    }
                })
                .await
                .unwrap();
            });
            let (pool, network) =
                WebSocketPool::new(WebSocketRelayFactory, PoolConfig::default()).unwrap();
            let relay = pool.relay(&url).unwrap();
            let network = tokio::spawn(network);
            let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
            let entered_tx = std::sync::Mutex::new(Some(entered_tx));
            let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
            let calls = Arc::new(AtomicUsize::new(0));
            let count = calls.clone();
            let (client, driver) =
                WebSocketClient::open(EventStore::new(), Capacity::new(2).unwrap(), move || {
                    if count.fetch_add(1, Ordering::SeqCst) == usize::from(initial) {
                        entered_tx
                            .lock()
                            .unwrap()
                            .take()
                            .unwrap()
                            .send(std::thread::current().id())
                            .unwrap();
                        release_rx
                            .recv_timeout(Duration::from_secs(3))
                            .expect("controller releases in-flight apply");
                    }
                    0
                });
            let owner = spawn_read(driver);
            let filter = applecider::Filter {
                authors: Some(vec![
                    "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798".into(),
                ]),
                kinds: Some(vec![1]),
                ..Default::default()
            };
            let mut lease = client.follow(&relay, filter.clone()).await.unwrap();
            if initial {
                while lease.report().accepted != 1 {
                    lease.changed().await.unwrap();
                }
            } else if case != "timeout" {
                while !matches!(lease.report().end, Some(FetchEnd::Eose)) {
                    lease.changed().await.unwrap();
                }
            }
            let (state, state_rx) = watch::channel((None, None));
            let (control_tx, control_rx) = watch::channel(None);
            let (done, retired) = std::sync::mpsc::sync_channel(1);
            let (arm_deadline, deadline_rx) = oneshot::channel();
            let initial_deadline = || Instant::now() + Duration::from_millis(100);
            let task = spawn_read(async move {
                let deadline = if case == "timeout" {
                    deadline_rx.await.unwrap()
                } else {
                    initial_deadline()
                };
                monitor(lease, deadline, state, control_rx).await;
                let _ = done.send(());
            });
            let runtime = tokio::runtime::Handle::current();
            let controller = std::thread::spawn(move || {
                let owner_thread = entered_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                if case == "timeout" {
                    // Start the real deadline only once apply holds the owner thread.
                    let deadline = initial_deadline();
                    arm_deadline.send(deadline).unwrap();
                    runtime.block_on(async {
                        tokio::time::sleep_until(deadline).await;
                    });
                } else {
                    control_tx.send_replace(Some(Ok("stop")));
                }
                // When concurrent execution is possible, force the bad ordering.
                // A serialized executor cannot retire while apply holds its thread.
                if owner_thread != root_thread {
                    retired.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                release_tx.send(()).unwrap();
                // Keep cancellation sender alive until report publication/retirement.
                (control_tx, owner_thread)
            });
            send_next.send(()).unwrap();
            task.await.unwrap();
            let (_control, _thread) = controller.join().unwrap();
            client.shutdown();
            let store = owner.await.unwrap();
            pool.shutdown();
            network.await.unwrap().unwrap();
            peer.await.unwrap();
            let (report, end) = state_rx.borrow().clone();
            let report = report.unwrap();
            assert_eq!(
                report.accepted,
                if case == "invalid" {
                    1
                } else if case == "duplicate" {
                    2
                } else {
                    1
                },
                "{case}: final accepted must include completed apply"
            );
            assert_eq!(
                report.invalid,
                usize::from(case == "invalid"),
                "{case}: invalid cannot become clean success"
            );
            assert_eq!(
                store
                    .timeline(&filter, Capacity::new(2).unwrap())
                    .events
                    .len(),
                1
            );
            assert_eq!(
                store
                    .seen_on(event()["id"].as_str().unwrap())
                    .unwrap()
                    .len(),
                1
            );
            let mut source = Source {
                state: state_rx.clone(),
                report: None,
                end: None,
                last: None,
            };
            source.update();
            assert_eq!(
                source.evidence(&url, true, false)["clean"],
                !matches!(case, "invalid" | "timeout")
            );
            assert_eq!(
                end,
                if case == "timeout" {
                    Some("timeout")
                } else {
                    None
                }
            );
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retirement_valid() {
    retirement_case("valid").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retirement_invalid() {
    retirement_case("invalid").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retirement_duplicate() {
    retirement_case("duplicate").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retirement_timeout_boundary() {
    retirement_case("timeout").await;
}

#[test]
fn restored_retention_budget_at_and_over_capacity() {
    assert!(!retention_uncertain(STORE_CAPACITY, 0));
    assert!(retention_uncertain(STORE_CAPACITY, 1));
    assert!(!retention_uncertain(STORE_CAPACITY - 1, 1));
    assert!(retention_uncertain(STORE_CAPACITY - 1, 2));
    assert!(!retention_uncertain(0, STORE_CAPACITY));
    assert!(retention_uncertain(0, STORE_CAPACITY + 1));
    assert!(retention_uncertain(1, usize::MAX));
}
#[test]
fn restored_first_snapshot_uses_restored_revision_baseline() {
    use applecider::Filter;
    let mut store = EventStore::new();
    let raw: applecider::Event = serde_json::from_value(serde_json::from_str::<Value>(include_str!("../dev/publish.pinned.json")).unwrap()["fixtures"][0].clone()).unwrap();
    let event = applecider::VerifiedEvent::try_from(raw).unwrap();
    for port in [17777, 17778, 17779] {
        store.insert(
            event.clone(),
            Some(
                applecider::relay::RelayIdentity::try_new(format!("ws://127.0.0.1:{port}/"))
                    .unwrap(),
            ),
            0,
        );
    }
    let baseline = store.revision();
    assert!(baseline > 1);
    let page = store.timeline(&Filter::default(), Capacity::new(1).unwrap());
    assert_eq!(snapshot(&page, Some(baseline))["coalesced"], false);
    assert_eq!(snapshot(&page, None)["coalesced"], true);
    assert_eq!(snapshot(&page, Some(baseline - 1))["coalesced"], false);
    assert_eq!(snapshot(&page, Some(baseline - 2))["coalesced"], true);
}
