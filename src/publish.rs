use crate::{Error, args, diagnostic};
use applecider::{
    Event, VerifiedEvent,
    relay::{
        ClientMessage, PoolConfig, PooledRelayError, PublishError, WebSocketPool,
        WebSocketRelayFactory,
    },
    transport::{ConnectionConfig, WebSocketConfig},
};
use futures::{FutureExt, StreamExt, future::join_all};
use serde_json::json;
use std::time::Duration;
use tokio::io::AsyncReadExt;

// Drain through EOF even after the bound fails. Keep memory bounded and allow
// callers to observe complete delivery before the invalid-input exit.
async fn input() -> Result<Event, Error> {
    let mut stdin = tokio::io::stdin();
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    let mut oversized = false;
    loop {
        let n = stdin.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > 65536 {
            oversized = true;
        }
        if !oversized {
            bytes.extend_from_slice(&chunk[..n]);
        }
    }
    if oversized {
        return Err("stdin exceeds 65536 bytes".into());
    }
    let event = crate::event::parse(&bytes)?;
    VerifiedEvent::try_from(event.clone())?;
    // Use exactly the public encoder used by the pinned SDK send path.
    if ClientMessage::Event(event.clone()).to_json()?.len() > 65536 {
        return Err("outbound EVENT exceeds 65536 bytes".into());
    }
    Ok(event)
}

pub async fn execute(args: args::Args) -> i32 {
    let event = tokio::select! {
        event = input() => match event {
            Ok(event) => event,
            Err(e) => { diagnostic(format_args!("applecider-cli: {:?}", e.to_string())); return 2; }
        },
        _ = tokio::signal::ctrl_c() => { diagnostic(format_args!("applecider-cli: interrupted before publication")); return 1; }
    };
    match run(args, event).await {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            diagnostic(format_args!("applecider-cli: {:?}", e.to_string()));
            1
        }
    }
}

pub(crate) struct Publication {
    pub reports: Vec<(&'static str, Option<String>)>,
    pub shutdown_ok: bool,
    pub interrupted: bool,
}

async fn run(args: args::Args, event: Event) -> Result<bool, Error> {
    let result = attempt(&args.urls, args.timeout, event.clone(), || Ok(())).await?;
    let mut clean = result.shutdown_ok;
    for (url, (outcome, message)) in args.urls.iter().zip(result.reports) {
        clean &= outcome == "accepted";
        crate::live::write(json!({"type":"publish", "relay":url, "id":event.id, "outcome":outcome, "message":message})).await?;
    }
    if !result.shutdown_ok {
        return Err("publication transport shutdown failed".into());
    }
    Ok(clean)
}

// Inert setup, final host authorization, then exactly one activation per relay.
// Both callers share cancellation, correlation, outcome and teardown ownership.
pub(crate) async fn attempt(
    urls: &[String],
    timeout: u64,
    event: Event,
    before_contact: impl FnOnce() -> Result<(), Error>,
) -> Result<Publication, Error> {
    attempt_with_stop(urls, timeout, event, before_contact, stop_signal()).await
}

pub(crate) type Stop = futures::future::Shared<futures::future::BoxFuture<'static, ()>>;
pub(crate) fn stop_signal() -> Stop {
    async {
        let _ = tokio::signal::ctrl_c().await;
    }
    .boxed()
    .shared()
}
pub(crate) fn stopped(stop: &Stop) -> bool {
    stop.clone().now_or_never().is_some()
}
#[derive(Default)]
pub(crate) struct Cleanup {
    #[cfg(test)]
    pub abort_network: bool,
    #[cfg(test)]
    pub failed_join: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}
pub(crate) async fn attempt_with_stop(
    urls: &[String],
    timeout: u64,
    event: Event,
    before_contact: impl FnOnce() -> Result<(), Error>,
    stop: Stop,
) -> Result<Publication, Error> {
    attempt_with_cleanup(
        urls,
        timeout,
        event,
        before_contact,
        stop,
        Cleanup::default(),
    )
    .await
}
pub(crate) async fn attempt_with_cleanup(
    urls: &[String],
    timeout: u64,
    event: Event,
    before_contact: impl FnOnce() -> Result<(), Error>,
    stop: Stop,
    cleanup: Cleanup,
) -> Result<Publication, Error> {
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
    let relays = urls
        .iter()
        .map(|url| pool.relay(url))
        .collect::<Result<Vec<_>, _>>()?;
    // Poll once to install the signal handler before synchronous host persistence.
    if stop.clone().now_or_never().is_some() {
        return Err("publication interrupted".into());
    }
    before_contact()?;
    if stop.clone().now_or_never().is_some() {
        return Err("publication interrupted".into());
    }
    let mut network = tokio::spawn(network);
    let reports = join_all(relays.iter().map(|relay| {
        let event = event.clone();
        let stop = stop.clone();
        async move {
            let mut operation = relay.publish_with_timeout(event, Duration::from_millis(timeout)).activate();
            tokio::select! {
                reply = operation.next() => match reply {
                    Some(Ok(ack)) => (if ack.accepted { "accepted" } else { "rejected" }, Some(ack.message)),
                    Some(Err(e)) => {
                        let outcome = if matches!(&e, PooledRelayError::Relay(PublishError::Admission(_) | PublishError::CapabilityMissing(_))) { "unsent" } else { "unknown" };
                        diagnostic(format_args!("applecider-cli: {:?}", e.to_string()));
                        (outcome, None)
                    },
                    None => ("unknown", None),
                },
                _ = stop => {
                    diagnostic(format_args!("applecider-cli: interrupted; publication outcome unknown"));
                    ("unknown", None)
                },
            }
        }
    })).await;
    // Every operation lease has retired before transport shutdown and output.
    pool.shutdown();
    // Test fault cancels the real owned task. The same join/retirement path
    // observes its actual JoinError; no successful result is rewritten.
    #[cfg(test)]
    if cleanup.abort_network {
        network.abort();
    }
    #[cfg(not(test))]
    let _ = cleanup;
    let shutdown = tokio::time::timeout(Duration::from_secs(2), &mut network).await;
    #[cfg(test)]
    if let (Some(observed), Ok(Err(error))) = (&cleanup.failed_join, &shutdown)
        && error.is_cancelled()
    {
        observed.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    let shutdown_ok = match shutdown {
        Ok(Ok(Ok(()))) => true,
        Ok(_) => false,
        Err(_) => {
            network.abort();
            let _ = network.await;
            false
        }
    };
    Ok(Publication {
        reports,
        shutdown_ok,
        interrupted: stopped(&stop),
    })
}
