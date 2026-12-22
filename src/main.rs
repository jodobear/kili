mod args;
#[cfg(unix)]
mod checkpoint;
mod clock;
mod event;
mod finite;
mod help;
mod live;
mod offline;
mod publish;
#[cfg(target_os = "linux")]
mod schedule;
mod verify;

use applecider::{
    client::FetchEnd,
    relay::{PoolConfig, PooledRelayError, ReadRelayFactory, RelayOperationError, RelayPool},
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
    // Escape serialized characters, never decoded string contents. Literal
    // backslash sequences and signed event fields keep their exact JSON values.
    let encoded = serde_json::to_string(&value)?;
    let mut start = 0;
    for (index, ch) in encoded.char_indices().filter(|(_, ch)| ch.is_control()) {
        out.write_all(&encoded.as_bytes()[start..index])?;
        write!(out, "\\u{:04x}", ch as u32)?;
        start = index + ch.len_utf8();
    }
    out.write_all(&encoded.as_bytes()[start..])?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

fn read_factory(args: &args::Args) -> Result<ReadRelayFactory, Error> {
    if args.public_read {
        Ok(ReadRelayFactory::public(&args.urls)?)
    } else {
        Ok(ReadRelayFactory::loopback())
    }
}

async fn run(args: args::Args) -> Result<bool, Error> {
    if args.live {
        return tokio::task::LocalSet::new()
            .run_until(live::run(args))
            .await;
    }
    let connection = ConnectionConfig {
        websocket: WebSocketConfig {
            max_message_size: 65536,
            max_frame_size: 65536,
            close_timeout: Duration::from_millis(250),
            ..Default::default()
        },
        ..Default::default()
    };
    let factory = read_factory(&args)?;
    let (pool, network) = RelayPool::new(
        factory,
        PoolConfig::default().with_connection_config(connection),
    )?;
    // Factory construction is inert. Validate all entries before starting drivers.
    let relays = args
        .urls
        .iter()
        .map(|s| pool.relay(s))
        .collect::<Result<Vec<_>, _>>()?;
    let store = EventStore::new().with_event_capacity(Capacity::new(STORE_CAPACITY)?);
    let (client, driver) = WebSocketClient::open(store, Capacity::new(8)?, clock::unix_seconds);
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
    let selected = finite::select(&store, &args)?;
    if args.selection == args::Selection::Count {
        record(
            &mut out,
            json!({"type":"count", "count":selected.len(), "limit":args.limit, "coverage":"unknown"}),
        )?;
    }
    for row in selected
        .into_iter()
        .filter(|_| args.selection != args::Selection::Count)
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
            diagnostic(format_args!(
                "kili: partial source {}",
                serde_json::to_string(url)?
            ));
        }
        record(&mut out, value)?;
    }
    Ok(clean)
}

fn diagnostic(message: std::fmt::Arguments<'_>) {
    // Diagnostics are best effort. A failed stderr must not replace the
    // operation's exit code or prevent remaining JSONL records.
    // Inherited pipes may remain full. Never let diagnostics own process exit.
    let message = message.to_string();
    let (sent, received) = std::sync::mpsc::sync_channel(1);
    let _ = std::thread::Builder::new()
        .name("diagnostic".into())
        .spawn(move || {
            let _ = writeln!(io::stderr().lock(), "{message}");
            let _ = sent.send(());
        });
    let _ = received.recv_timeout(Duration::from_millis(50));
}

fn write_help(text: &str) -> i32 {
    match io::stdout().write_all(text.as_bytes()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

#[tokio::main(worker_threads = 2)]
async fn main() {
    let parsed = std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "arguments must be valid UTF-8")
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(args::Args::parse);
    let code = match parsed {
        Ok(None) => write_help(help::MAIN),
        Ok(Some(args::Command::Help(text))) => write_help(text),
        Err(e) => {
            diagnostic(format_args!("kili: {e}"));
            2
        }
        Ok(Some(args::Command::Serve(path))) => match relay::run(&path).await {
            Ok(()) => 0,
            Err(error) => {
                diagnostic(format_args!("kili: serve: {error}"));
                2
            }
        },
        Ok(Some(args::Command::Schedule(args))) => {
            #[cfg(target_os = "linux")]
            {
                schedule::execute(args).await
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = args;
                diagnostic(format_args!("kili: schedule requires Linux"));
                2
            }
        }
        Ok(Some(args::Command::Offline(args))) => offline::execute(args).await,
        Ok(Some(args::Command::Filter(filter))) => match live::write(
            serde_json::to_value(filter).expect("Filter serialization is infallible"),
        )
        .await
        {
            Ok(()) => 0,
            Err(e) => {
                diagnostic(format_args!("kili: {e:?}"));
                1
            }
        },
        Ok(Some(args::Command::Verify { jsonl })) => verify::execute(jsonl).await,
        Ok(Some(args::Command::Request(args))) if args.publish => publish::execute(*args).await,
        Ok(Some(args::Command::Request(args))) => match run(*args).await {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(e) => {
                // Debug string escaping prevents untrusted terminal controls.
                diagnostic(format_args!("kili: {:?}", e.to_string()));
                1
            }
        },
    };
    std::process::exit(code);
}

#[cfg(all(test, target_os = "linux"))]
mod process_test {
    include!("process_test.rs");
    include!("process_test_tests.rs");
}
