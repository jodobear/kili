mod scenario;

use applecider::event::{Event, VerifiedEvent};
use futures::{SinkExt, StreamExt};
use scenario::{ClientFrame, PublishAction, Reads, Reply, Scenario};
use serde_json::{Value, json};
use std::{
  collections::BTreeMap,
  io::{BufRead, Read, Write},
  path::Path,
  time::Duration,
};
use tokio::{
  net::{TcpListener, TcpStream},
  sync::oneshot,
  time::{Instant, timeout},
};
use tokio_tungstenite::{
  WebSocketStream,
  tungstenite::{Message, protocol::WebSocketConfig},
};

type Result<T> = std::result::Result<T, &'static str>;

struct Log {
  writer: std::sync::mpsc::SyncSender<String>,
  seq: u64,
  events: u64,
  eose: u64,
  requests: usize,
  connections: u64,
  active_connection: Option<u64>,
  connection_start: (usize, u64, u64, usize, u64),
  publishes: usize,
  acks: u64,
  publication: bool,
}
impl Log {
  fn new(publication: bool) -> (Self, oneshot::Receiver<Result<()>>) {
    let (writer, records) = std::sync::mpsc::sync_channel::<String>(256);
    let (done, finished) = oneshot::channel();
    std::thread::spawn(move || {
      let result = (|| {
        let mut stdout = std::io::stdout().lock();
        for record in records {
          writeln!(stdout, "{record}")
            .and_then(|()| stdout.flush())
            .map_err(|_| "stdout unavailable")?;
        }
        Ok(())
      })();
      let _ = done.send(result);
    });
    (
      Self {
        writer,
        seq: 0,
        events: 0,
        eose: 0,
        requests: 0,
        connections: 0,
        active_connection: None,
        connection_start: (0, 0, 0, 0, 0),
        publishes: 0,
        acks: 0,
        publication,
      },
      finished,
    )
  }
  async fn finish(self, finished: oneshot::Receiver<Result<()>>) -> Result<()> {
    drop(self.writer);
    timeout(Duration::from_millis(500), finished)
      .await
      .map_err(|_| "stdout drain timeout")?
      .map_err(|_| "stdout writer stopped")?
  }
  fn emit(&mut self, mut value: Value) -> Result<()> {
    self.seq += 1;
    value["seq"] = self.seq.into();
    self
      .writer
      .try_send(value.to_string())
      .map_err(|_| "stdout backlog or writer failure")
  }
  fn disconnect(&mut self, reason: &str) -> Result<()> {
    if let Some(connection) = self.active_connection.take() {
      let mut record = json!({"type":"disconnect","connection":connection,"reason":reason,"requests":self.requests-self.connection_start.0,"events":self.events-self.connection_start.1,"eose":self.eose-self.connection_start.2});
      if self.publication {
        record["publishes"] = (self.publishes - self.connection_start.3).into();
        record["acks"] = (self.acks - self.connection_start.4).into();
      }
      self.emit(record)?;
    }
    Ok(())
  }
}

fn stop_input() -> oneshot::Receiver<()> {
  let (tx, rx) = oneshot::channel();
  // A detached OS thread avoids Tokio stdin's blocking runtime shutdown.
  std::thread::spawn(move || {
    let mut input = std::io::BufReader::new(std::io::stdin());
    loop {
      let mut line = String::new();
      match input.by_ref().take(257).read_line(&mut line) {
        Ok(0) | Err(_) => break,
        Ok(_) if line.len() > 256 || line.trim() == "stop" => break,
        _ => {}
      }
    }
    let _ = tx.send(());
  });
  rx
}

/// Run one scripted loopback relay until stdin signals stop or reaches EOF.
/// Call once per process. This command owns stdin and the JSONL stdout stream.
pub async fn run(path: &Path) -> Result<()> {
  let scenario = Scenario::load(path)?;
  let listener = TcpListener::bind("127.0.0.1:0")
    .await
    .map_err(|_| "bind failed")?;
  let url = format!(
    "ws://{}/",
    listener
      .local_addr()
      .map_err(|_| "local address unavailable")?
  );
  let (mut log, mut finished) = Log::new(matches!(scenario, Scenario::Publication { .. }));
  log.emit(json!({"type":"ready","url":url}))?;
  let mut stop = stop_input();
  let result = tokio::select! {
    biased;
    _ = &mut stop => Ok(()),
    // While the sender is live, writer completion means output failed.
    output = &mut finished => return Err(match output {
      Ok(Err(error)) => error,
      _ => "stdout writer stopped",
    }),
    result = serve(&listener, &scenario, &mut log) => result,
  };
  // Dropping serve retires every pending callback and closes its owned socket.
  drop(listener);
  log.disconnect(if result.is_ok() { "shutdown" } else { "error" })?;
  let mut record = json!({"type":"shutdown","requests":log.requests,"events":log.events,"eose":log.eose,"connections":log.connections,"ok":result.is_ok()});
  if log.publication {
    record["publishes"] = log.publishes.into();
    record["acks"] = log.acks.into();
  }
  log.emit(record)?;
  log.finish(finished).await?;
  result
}

async fn serve(listener: &TcpListener, scenario: &Scenario, log: &mut Log) -> Result<()> {
  let mut reads = scenario.reads();
  loop {
    let (tcp, _) = listener.accept().await.map_err(|_| "accept failed")?;
    let config = WebSocketConfig::default()
      .max_message_size(Some(65_536))
      .max_frame_size(Some(65_536));
    let socket = timeout(
      Duration::from_secs(1),
      tokio_tungstenite::accept_async_with_config(tcp, Some(config)),
    )
    .await
    .map_err(|_| "handshake timeout")?
    .map_err(|_| "invalid websocket handshake")?;
    log.connections += 1;
    log.active_connection = Some(log.connections);
    log.connection_start = (log.requests, log.events, log.eose, log.publishes, log.acks);
    let result = session(socket, scenario, &mut reads, log).await;
    log.disconnect(match result {
      Ok(reason) => reason,
      Err(_) => "error",
    })?;
    result?;
  }
}

struct RequestState {
  number: usize,
  events: usize,
  eose: usize,
}

enum Pending {
  Read(String, Reply),
  Publish {
    number: usize,
    fixture: usize,
    action: PublishAction,
  },
}

async fn session(
  mut socket: WebSocketStream<TcpStream>,
  scenario: &Scenario,
  reads: &mut Reads<'_>,
  log: &mut Log,
) -> Result<&'static str> {
  let connection = log.connections;
  let mut active: BTreeMap<String, RequestState> = BTreeMap::new();
  let mut pending: BTreeMap<(Instant, u64), Pending> = BTreeMap::new();
  let mut order = 0;
  loop {
    let next = pending.first_key_value().map(|(key, _)| key.0);
    tokio::select! {
      // CLOSE already readable at a deadline retires that deadline first.
      biased;
      incoming = socket.next() => {
        let Some(Ok(message)) = incoming else { return Ok("peer"); };
        let text = match message {
          Message::Text(text) => text,
          Message::Close(_) => return Ok("peer"),
          Message::Ping(_) | Message::Pong(_) => continue,
          _ => return Err("unsupported client frame"),
        };
        let ClientFrame { fields: frame, filters } = serde_json::from_str(&text).map_err(|_| "invalid client JSON")?;
        if frame.first().and_then(Value::as_str) == Some("EVENT") {
          let expected = scenario.publications().get(log.publishes).ok_or("unexpected publication")?;
          if frame.len() != 2 { return Err("invalid publication frame"); }
          let (_, event): (String, Event) = serde_json::from_str(&text).map_err(|_| "invalid publication event")?;
          let verified = VerifiedEvent::try_from(event).map_err(|_| "invalid signed publication")?;
          let canonical = serde_json::to_value(verified.as_event()).map_err(|_| "cannot encode publication")?;
          let fixture = serde_json::to_value(&scenario.fixtures()[expected.fixture]).map_err(|_| "cannot encode fixture")?;
          if frame[1] != canonical || canonical != fixture { return Err("publication differs from script"); }
          log.publishes += 1;
          let number = log.publishes;
          log.emit(json!({"type":"publish","connection":connection,"publication":number}))?;
          let now = Instant::now();
          for action in &expected.actions {
            order += 1;
            pending.insert((now + Duration::from_millis(action.after_ms()), order), Pending::Publish { number, fixture: expected.fixture, action: action.clone() });
          }
          continue;
        }
        let id = frame.get(1).and_then(Value::as_str).filter(|id| !id.is_empty() && id.chars().count() <= 64)
          .ok_or("invalid subscription id")?.to_owned();
        match frame.first().and_then(Value::as_str) {
          Some("REQ") => {
            let available = !active.contains_key(&id) && active.len() < 64;
            let (expectation, expected) = reads.admit(&filters, available)?;
            log.requests += 1;
            let state = RequestState { number: log.requests, events: 0, eose: 0 };
            let mut record = json!({"type":"REQ","connection":connection,"request":state.number,"filters":expected.filters.len(),"events":0,"eose":0});
            if matches!(scenario, Scenario::ConcurrentReads { .. }) {
              record["expectation"] = expectation.into();
            }
            log.emit(record)?;
            active.insert(id.clone(), state);
            let now = Instant::now();
            for action in &expected.actions {
              order += 1;
              pending.insert((now + Duration::from_millis(action.after_ms()), order), Pending::Read(id.clone(), action.reply()));
            }
          }
          Some("CLOSE") if frame.len() == 2 => {
            let state = active.remove(&id).ok_or("CLOSE has no active request")?;
            pending.retain(|_, reply| !matches!(reply, Pending::Read(subscription, _) if *subscription == id));
            log.emit(json!({"type":"CLOSE","connection":connection,"request":state.number,"events":state.events,"eose":state.eose}))?;
          }
          _ => return Err("unsupported client command"),
        }
      }
      _ = async { if let Some(at) = next { tokio::time::sleep_until(at).await } else { std::future::pending::<()>().await } } => {
        let (_, pending_reply) = pending.pop_first().ok_or("missing pending action")?;
        let (id, reply) = match pending_reply {
          Pending::Read(id, reply) => (id, reply),
          Pending::Publish { number, fixture, action } => {
            match action {
              PublishAction::Ok { accepted, message, .. } => {
                let frame = json!(["OK", scenario.fixtures()[fixture].id, accepted, message]);
                timeout(Duration::from_millis(500), socket.send(Message::Text(frame.to_string().into())))
                  .await.map_err(|_| "write timeout")?.map_err(|_| "write failed")?;
                log.acks += 1;
                log.emit(json!({"type":"OK","connection":connection,"publication":number,"accepted":accepted}))?;
              }
              PublishAction::Disconnect { .. } => {
                timeout(Duration::from_millis(500), socket.close(None)).await.map_err(|_| "close timeout")?.map_err(|_| "close failed")?;
                return Ok("script");
              }
            }
            continue;
          }
        };
        let state = active.get_mut(&id).ok_or("retired action survived")?;
        let (kind, frame) = match reply {
          Reply::Event { fixture } => ("EVENT", json!(["EVENT",id,scenario.fixtures()[fixture]])),
          Reply::Eose => ("EOSE", json!(["EOSE",id])),
          Reply::Disconnect => {
            timeout(Duration::from_millis(500), socket.close(None)).await.map_err(|_| "close timeout")?.map_err(|_| "close failed")?;
            return Ok("script");
          }
        };
        timeout(Duration::from_millis(500), socket.send(Message::Text(frame.to_string().into())))
          .await.map_err(|_| "write timeout")?.map_err(|_| "write failed")?;
        if kind == "EVENT" { state.events += 1; log.events += 1; } else { state.eose += 1; log.eose += 1; }
        log.emit(json!({"type":kind,"connection":connection,"request":state.number,"events":state.events,"eose":state.eose}))?;
      }
    }
  }
}
