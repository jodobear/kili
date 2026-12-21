use crate::{Error, STORE_CAPACITY, args, record};
#[cfg(any(not(unix), test))]
use applecider::store::EventStore;
use applecider::{
    client::{FetchEnd, FetchError, RelayFetch},
    relay::{Nip01Codec, PoolConfig, WebSocketPool, WebSocketRelayFactory},
    sdk::{Live, WebSocketClient},
    streams::Capacity,
    transport::{ConnectionConfig, ManagedSocket, WebSocketConfig},
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::{Instant, timeout},
};

// Store apply and report-read/retirement must share one executor thread.
fn spawn_read<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    // SDK apply is synchronous. Keeping every owner/monitor here makes its
    // store update + report publication atomic against report-read + lease drop.
    tokio::task::spawn_local(future)
}

type Report = RelayFetch<FetchError<Nip01Codec<ManagedSocket>>>;
struct Source {
    state: tokio::sync::watch::Receiver<(Option<Report>, Option<&'static str>)>,
    report: Option<Report>,
    end: Option<&'static str>,
    last: Option<Value>,
}
impl Source {
    fn update(&mut self) {
        let (report, end) = self.state.borrow().clone();
        self.report = report;
        self.end = end;
    }

    fn evidence(&self, url: &str, terminal: bool, uncertain: bool) -> Value {
        let r = self.report.as_ref();
        let eose = r.is_some_and(|r| matches!(r.end, Some(FetchEnd::Eose)));
        let clean = self.end.is_none()
            && eose
            && r.is_some_and(|r| {
                r.invalid == 0
                    && r.unmatched == 0
                    && r.undecodable == 0
                    && r.dropped == 0
                    && r.future_dated == 0
            });
        let end = self.end.unwrap_or(if eose {
            if terminal { "stopped" } else { "eose" }
        } else if terminal {
            "stopped"
        } else {
            "pending"
        });
        let error = match r.and_then(|r| r.end.as_ref()) {
            Some(FetchEnd::Closed { message }) => Some(message.clone()),
            Some(FetchEnd::Failed(e)) => Some(e.to_string()),
            _ if self.end == Some("timeout") => Some("initial EOSE deadline elapsed".into()),
            _ if self.end == Some("failure") => Some("live read admission failed".into()),
            _ => None,
        };
        let mut v = json!({"type":"relay", "relay":url, "end":end, "terminal":terminal || self.end.is_some(),
            "eose":eose, "error":error, "clean":clean, "coverage":"unknown", "retention_uncertain":uncertain});
        if let Some(r) = r {
            for (key, value) in [
                ("accepted", r.accepted),
                ("invalid", r.invalid),
                ("unmatched", r.unmatched),
                ("undecodable", r.undecodable),
                ("dropped", r.dropped),
                ("future_dated", r.future_dated),
                ("id_mismatch", r.id_mismatch),
                ("id_mismatch_control", r.id_mismatch_control),
            ] {
                v[key] = json!(value);
            }
        }
        v
    }
}
pub(crate) async fn write(value: Value) -> Result<(), Error> {
    let mut bytes = Vec::new();
    record(&mut bytes, value)?;
    // Tokio owns blocking stdio work. A stalled pipe must not prevent SDK cleanup.
    timeout(Duration::from_millis(500), async {
        let mut out = tokio::io::stdout();
        out.write_all(&bytes).await?;
        out.flush().await
    })
    .await
    .map_err(|_| "stdout write deadline elapsed")??;
    Ok(())
}
async fn stop() -> Result<&'static str, Error> {
    let mut input = tokio::io::stdin();
    for (index, expected) in b"stop\n".iter().enumerate() {
        let mut byte = [0];
        if input.read(&mut byte).await? == 0 {
            return if index == 0 {
                Ok("eof")
            } else {
                Err("incomplete stdin stop command".into())
            };
        }
        if byte[0] != *expected {
            return Err("expected stdin stop newline or EOF".into());
        }
    }
    Ok("stop")
}
fn uncertain(sources: &[Source], cached: usize) -> bool {
    let accepted = sources
        .iter()
        .filter_map(|s| s.report.as_ref())
        .fold(0usize, |n, r| n.saturating_add(r.accepted));
    retention_uncertain(cached, accepted)
}
fn retention_uncertain(cached: usize, accepted: usize) -> bool {
    cached.saturating_add(accepted) > STORE_CAPACITY
}
fn snapshot(page: &applecider::store::Timeline, previous: Option<u64>) -> Value {
    let events: Vec<_> = page.events.iter().map(|e| e.as_event()).collect();
    json!({"type":"snapshot", "revision":page.revision, "coalesced":page.revision > previous.unwrap_or(0).saturating_add(1),
        "coverage":"unknown", "events":events})
}
// One owner per lease. Report changes and deadline never wait for output.
async fn monitor(
    mut lease: Live<FetchError<Nip01Codec<ManagedSocket>>>,
    deadline: Instant,
    state: tokio::sync::watch::Sender<(Option<Report>, Option<&'static str>)>,
    mut control: tokio::sync::watch::Receiver<Option<Result<&'static str, String>>>,
) {
    let mut eose = false;
    loop {
        let report = lease.report();
        let end = match &report.end {
            Some(FetchEnd::Closed { .. }) => Some("closed"),
            Some(FetchEnd::Failed(_)) => Some("failure"),
            Some(FetchEnd::Eose) => {
                eose = true;
                None
            }
            None => None,
        };
        state.send_replace((Some(report), end));
        if end.is_some() || control.borrow().is_some() {
            return;
        }
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(deadline), if !eose => {
                state.send_replace((Some(lease.report()),Some("timeout")));
                return;
            }
            _ = control.changed() => {},
            changed = lease.changed() => {
                if changed.is_err() {
                    state.send_replace((Some(lease.report()),Some("failure")));
                    return;
                }
            }
        }
    }
}
pub async fn run(args: args::Args) -> Result<bool, Error> {
    #[cfg(unix)]
    let store = crate::checkpoint::prepare(&args)?;
    #[cfg(not(unix))]
    let store = EventStore::new().with_event_capacity(Capacity::new(STORE_CAPACITY)?);
    let connection = ConnectionConfig {
        websocket: WebSocketConfig {
            max_message_size: 65536,
            max_frame_size: 65536,
            close_timeout: Duration::from_millis(250),
            ..Default::default()
        },
        ..Default::default()
    };
    let (pool, network) = WebSocketPool::new(
        WebSocketRelayFactory,
        PoolConfig::default().with_connection_config(connection),
    )?;
    let relays = args
        .urls
        .iter()
        .map(|u| pool.relay(u))
        .collect::<Result<Vec<_>, _>>()?;
    let cached = store.len();
    let initial_revision = store.revision();
    let (client, driver) =
        WebSocketClient::open(store, Capacity::new(8)?, crate::clock::unix_seconds);
    let network = tokio::spawn(network);
    let owner = spawn_read(driver);
    let (control_tx, mut control) = tokio::sync::watch::channel(None);
    let input_control = control_tx.clone();
    let input = tokio::spawn(async move {
        let result = tokio::select! {
            r = stop() => r.map_err(|e|e.to_string()),
            _ = tokio::signal::ctrl_c() => Err("interrupted; requests stopped".into()),
        };
        input_control.send_replace(Some(result));
    });
    let mut monitors = Vec::new();
    let mut sources = Vec::new();
    for relay in &relays {
        let deadline = Instant::now() + Duration::from_millis(args.timeout);
        let (state, rx) = tokio::sync::watch::channel((None, None));
        match client.follow(relay, args.filter.clone()).await {
            Ok(lease) => {
                monitors.push(spawn_read(monitor(lease, deadline, state, control.clone())))
            }
            Err(_) => {
                state.send_replace((None, Some("failure")));
            }
        }
        sources.push(Source {
            state: rx,
            report: None,
            end: None,
            last: None,
        });
    }
    let size = Capacity::new(args.limit)?;
    let mut revision = None;
    let result = async {
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            // Finish each JSONL write before honoring stop. Cancelling write_all
            // can otherwise leave a partial record followed by successful output.
            tokio::select! {
                _ = control.changed() => {
                    if let Some(result) = control.borrow().clone() {return result.map_err(Error::from);}
                },
                _ = tick.tick() => {}
            }
            for source in &mut sources {
                source.update();
            }
            let page = client.timeline(&args.filter, size).await?;
            if revision != Some(page.revision) {
                write(snapshot(&page, revision.or(Some(initial_revision)))).await?;
                revision = Some(page.revision);
            }
            let uncertain = uncertain(&sources, cached);
            for (source, url) in sources.iter_mut().zip(&args.urls) {
                let evidence = source.evidence(url, false, uncertain);
                if source.last.as_ref() != Some(&evidence) {
                    write(evidence.clone()).await?;
                    source.last = Some(evidence);
                }
            }
            if sources.iter().all(|s| s.end.is_some()) {
                return Ok::<_, Error>("sources-ended");
            }
        }
    }
    .await;
    // Always retire both owners, including cancelled or stalled output writes.
    control_tx.send_replace(Some(Ok("sources-ended")));
    input.abort();
    let _ = input.await;
    let mut monitor_error = None;
    for task in monitors {
        if let Err(error) = task.await {
            monitor_error = Some(error);
        }
    }
    client.shutdown();
    let store = owner.await;
    for source in &mut sources {
        source.update();
    }
    pool.shutdown();
    let drained = network.await;
    let store = store?;
    drained??;
    if let Some(error) = monitor_error {
        return Err(error.into());
    }
    #[cfg(unix)]
    if let Some(path) = &args.checkpoint_out {
        store
            .save_checkpoint(path, crate::checkpoint::MAX_BYTES)
            .map_err(|error| {
                format!("checkpoint save failed; inspect destination before retry: {error}")
            })?;
    }
    let reason = result?;
    let uncertain = uncertain(&sources, cached);
    let page = store.timeline(&args.filter, size);
    write(snapshot(&page, revision.or(Some(initial_revision)))).await?;
    for row in &page.events {
        let event = row.as_event();
        let seen: Vec<_> = store
            .seen_on(&event.id)
            .into_iter()
            .flatten()
            .map(|s| s.as_str())
            .collect();
        write(json!({"type":"event", "event":event, "sources":seen})).await?;
    }
    let mut clean = !uncertain;
    for (source, url) in sources.iter().zip(&args.urls) {
        let evidence = source.evidence(url, true, uncertain);
        clean &= evidence["clean"] == true;
        write(evidence).await?;
    }
    write(json!({"type":"stopped", "reason":reason, "clean":clean, "coverage":"unknown", "retention_uncertain":uncertain})).await?;
    Ok(clean)
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
