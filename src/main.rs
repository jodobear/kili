mod args;

use applecider::{
    client::FetchEnd,
    relay::{
        PoolConfig, PooledRelayError, RelayOperationError, WebSocketPool, WebSocketRelayFactory,
    },
    sdk::WebSocketClient,
    store::EventStore,
    streams::Capacity,
    transport::{ConnectionConfig, WebSocketConfig},
};
use futures::future::join_all;
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    time::Duration,
};

type Error = Box<dyn std::error::Error + Send + Sync>;
const STORE_CAPACITY: usize = 8192;

fn record(out: &mut impl Write, value: Value) -> Result<(), Error> {
    serde_json::to_writer(&mut *out, &value)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

async fn run(args: args::Args) -> Result<bool, Error> {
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
    // Factory construction is inert. Validate all entries before starting drivers.
    let relays = args
        .urls
        .iter()
        .map(|s| pool.relay(s))
        .collect::<Result<Vec<_>, _>>()?;
    let store = EventStore::new().with_event_capacity(Capacity::new(STORE_CAPACITY)?);
    let (client, driver) = WebSocketClient::open(store, Capacity::new(8)?, || 0);
    let network = tokio::spawn(network);
    let owner = tokio::spawn(driver);
    let reads = join_all(relays.iter().map(|relay| {
        client.refresh(
            relay,
            args.filter.clone(),
            Duration::from_millis(args.timeout),
        )
    }));
    let mut cancelled = false;
    let reports = tokio::select! {
        result = reads => Some(result),
        _ = tokio::signal::ctrl_c() => { cancelled = true; None }
    };
    // Both owners stop and join before output, including interruption and broken stdout.
    client.shutdown();
    let store = owner.await;
    pool.shutdown();
    let network = network.await;
    let store = store?;
    network??;
    if cancelled {
        return Err("interrupted; requests stopped".into());
    }
    let reports = reports.ok_or("missing request reports")?;
    // Accepted counts include duplicates. Conservative budget flag prevents silent
    // eviction claims without duplicating the SDK's bounded store.
    let retention_uncertain = reports
        .iter()
        .filter_map(|r| r.as_ref().ok())
        .map(|r| r.accepted)
        .sum::<usize>()
        > STORE_CAPACITY;
    let mut clean = !retention_uncertain;
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for row in store
        .timeline(&args.filter, Capacity::new(args.limit)?)
        .events
    {
        let event = row.as_event();
        let sources: Vec<_> = store
            .seen_on(&event.id)
            .into_iter()
            .flatten()
            .map(|s| s.as_str())
            .collect();
        record(
            &mut out,
            json!({"type":"event", "event":event, "sources":sources}),
        )?;
    }
    for (url, report) in args.urls.iter().zip(reports) {
        let value = match report {
            Ok(r) => {
                let (end, error) = match &r.end {
                    Some(FetchEnd::Eose) => ("eose", None),
                    Some(FetchEnd::Closed { message }) => ("closed", Some(message.clone())),
                    Some(FetchEnd::Failed(PooledRelayError::Relay(
                        RelayOperationError::Timeout { .. },
                    ))) => ("timeout", Some("request deadline elapsed".into())),
                    Some(FetchEnd::Failed(e)) => ("failure", Some(e.to_string())),
                    None => (
                        "failure",
                        Some("request ended without terminal report".into()),
                    ),
                };
                let source_clean = end == "eose"
                    && r.invalid == 0
                    && r.undecodable == 0
                    && r.unmatched == 0
                    && r.dropped == 0
                    && r.future_dated == 0;
                clean &= source_clean;
                json!({"type":"relay", "relay":url, "end":end, "error":error,
                    "clean":source_clean, "coverage":"unknown", "retention_uncertain":retention_uncertain,
                    "accepted":r.accepted, "invalid":r.invalid, "unmatched":r.unmatched,
                    "undecodable":r.undecodable, "dropped":r.dropped, "future_dated":r.future_dated,
                    "id_mismatch":r.id_mismatch, "id_mismatch_control":r.id_mismatch_control})
            }
            Err(e) => {
                clean = false;
                json!({"type":"relay", "relay":url, "end":"failure", "error":e.to_string(),
                    "clean":false, "coverage":"unknown", "retention_uncertain":retention_uncertain})
            }
        };
        if value["clean"] != true || retention_uncertain {
            eprintln!(
                "applecider-cli: partial source {}",
                serde_json::to_string(url)?
            );
        }
        record(&mut out, value)?;
    }
    Ok(clean)
}

#[tokio::main(worker_threads = 2)]
async fn main() {
    let code = match args::Args::parse(std::env::args().skip(1).collect()) {
        Ok(None) => match io::stdout().write_all(args::HELP.as_bytes()) {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Err(e) => {
            eprintln!("applecider-cli: {e}");
            2
        }
        Ok(Some(args)) => match run(args).await {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(e) => {
                // Debug string escaping prevents untrusted terminal controls.
                eprintln!("applecider-cli: {:?}", e.to_string());
                1
            }
        },
    };
    std::process::exit(code);
}
