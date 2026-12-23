use applecider::relay::RelayIdentity;
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
  io::ErrorKind,
  net::SocketAddr,
  path::PathBuf,
  process::Stdio,
  sync::atomic::{AtomicU64, Ordering},
  time::Duration,
};
use tokio::{
  io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
  net::TcpStream,
  process::{Child, ChildStdout, Command},
  time::timeout,
};
use tokio_tungstenite::{WebSocketStream, connect_async, tungstenite::Message};

mod concurrent;

type Socket = WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;
const WAIT: Duration = Duration::from_secs(4);
static SERIAL: AtomicU64 = AtomicU64::new(0);

struct Input(PathBuf);
impl Input {
  fn new(value: &Value) -> Self {
    Self::raw(value.to_string().as_bytes())
  }
  fn raw(bytes: &[u8]) -> Self {
    let path = std::env::temp_dir().join(format!(
      "relay-{}-{}.json",
      std::process::id(),
      SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).unwrap();
    Self(path)
  }
}
impl Drop for Input {
  fn drop(&mut self) {
    let _ = std::fs::remove_file(&self.0);
  }
}
fn example() -> Value {
  serde_json::from_str(include_str!("../scenarios/read.json")).unwrap()
}
fn request(actions: Value) -> Value {
  json!({"filters":example()["requests"][0]["filters"],"actions":actions})
}
fn script(requests: Value) -> Value {
  json!({"mode":"ordered_reads","fixtures":example()["fixtures"],"requests":requests})
}
fn command(input: &Input) -> Command {
  let mut cmd = Command::new(env!("CARGO_BIN_EXE_kili"));
  cmd
    .arg("serve")
    .arg("--scenario")
    .arg(&input.0)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
  cmd
}
struct Relay {
  child: Child,
  lines: Lines<BufReader<ChildStdout>>,
  url: String,
  address: SocketAddr,
  records: Vec<Value>,
  _input: Input,
}
impl Relay {
  async fn start(value: Value) -> Self {
    let input = Input::new(&value);
    let mut child = command(&input).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let ready: Value = serde_json::from_str(
      &timeout(WAIT, lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["seq"], 1);
    let url = ready["url"].as_str().unwrap().to_owned();
    let port = url
      .strip_prefix("ws://127.0.0.1:")
      .unwrap()
      .strip_suffix('/')
      .expect("ready URL must include canonical root slash");
    assert!(!port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()));
    let port: u16 = port.parse().unwrap();
    assert!(port > 0);
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    assert_eq!(url, format!("ws://{address}/"));
    assert_eq!(RelayIdentity::try_new(&url).unwrap().as_str(), url);
    Self {
      child,
      lines,
      url,
      address,
      records: vec![ready],
      _input: input,
    }
  }
  async fn socket(&self) -> Socket {
    timeout(WAIT, connect_async(&self.url))
      .await
      .unwrap()
      .unwrap()
      .0
  }
  async fn record(&mut self) -> Value {
    let record: Value = serde_json::from_str(
      &timeout(WAIT, self.lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap(),
    )
    .unwrap();
    assert_eq!(record["seq"], self.records.len() + 1);
    self.records.push(record.clone());
    record
  }
  async fn until(&mut self, kind: &str) -> Value {
    loop {
      let v = self.record().await;
      if v["type"] == kind {
        return v;
      }
    }
  }
  async fn stop(mut self, eof: bool) -> Vec<Value> {
    let mut stdin = self.child.stdin.take().unwrap();
    if !eof {
      stdin.write_all(b"stop\n").await.unwrap();
    }
    drop(stdin);
    assert!(
      timeout(WAIT, self.child.wait())
        .await
        .unwrap()
        .unwrap()
        .success()
    );
    while let Some(line) = timeout(WAIT, self.lines.next_line())
      .await
      .unwrap()
      .unwrap()
    {
      self.records.push(serde_json::from_str(&line).unwrap());
    }
    assert_eq!(self.records.last().unwrap()["type"], "shutdown");
    assert_eq!(
      timeout(WAIT, TcpStream::connect(self.address))
        .await
        .unwrap()
        .unwrap_err()
        .kind(),
      ErrorKind::ConnectionRefused
    );
    self.records
  }
}
async fn send(socket: &mut Socket, value: Value) {
  timeout(WAIT, socket.send(Message::Text(value.to_string().into())))
    .await
    .unwrap()
    .unwrap();
}
async fn req(socket: &mut Socket, id: &str) {
  send(
    socket,
    json!(["REQ", id, example()["requests"][0]["filters"][0]]),
  )
  .await;
}
async fn receive(socket: &mut Socket) -> Value {
  let msg = timeout(WAIT, socket.next())
    .await
    .unwrap()
    .unwrap()
    .unwrap();
  serde_json::from_str(msg.to_text().unwrap()).unwrap()
}
async fn closed(socket: &mut Socket) {
  let msg = timeout(WAIT, socket.next()).await.unwrap();
  assert!(matches!(
    msg,
    None | Some(Err(_)) | Some(Ok(Message::Close(_)))
  ));
}

#[tokio::test]
async fn immediate_duplicates_exact_transcript_repeat() {
  for id in ["first", "different-secret-id"] {
    let mut relay = Relay::start(example()).await;
    let mut socket = relay.socket().await;
    req(&mut socket, id).await;
    assert_eq!(
      receive(&mut socket).await,
      json!(["EVENT", id, example()["fixtures"][0]])
    );
    assert_eq!(
      receive(&mut socket).await,
      json!(["EVENT", id, example()["fixtures"][0]])
    );
    assert_eq!(receive(&mut socket).await, json!(["EOSE", id]));
    send(&mut socket, json!(["CLOSE", id])).await;
    assert_eq!(
      relay.until("CLOSE").await,
      json!({"type":"CLOSE","seq":6,"connection":1,"request":1,"events":2,"eose":1})
    );
    let records = relay.stop(false).await;
    let expected = [
      json!({"type":"REQ","seq":2,"connection":1,"request":1,"filters":1,"events":0,"eose":0}),
      json!({"type":"EVENT","seq":3,"connection":1,"request":1,"events":1,"eose":0}),
      json!({"type":"EVENT","seq":4,"connection":1,"request":1,"events":2,"eose":0}),
      json!({"type":"EOSE","seq":5,"connection":1,"request":1,"events":2,"eose":1}),
      json!({"type":"CLOSE","seq":6,"connection":1,"request":1,"events":2,"eose":1}),
      json!({"type":"disconnect","seq":7,"connection":1,"reason":"shutdown","requests":1,"events":2,"eose":1}),
      json!({"type":"shutdown","seq":8,"requests":1,"events":2,"eose":1,"connections":1,"ok":true}),
    ];
    assert_eq!(&records[1..], expected);
    assert!(!serde_json::to_string(&records).unwrap().contains(id));
    closed(&mut socket).await;
  }
}

#[tokio::test]
async fn close_retires_timer_sibling_continues_and_id_can_be_reused() {
  let mut relay = Relay::start(script(json!([
    request(json!([{"after_ms":100,"type":"event","fixture":0}])),
    request(json!([{"after_ms":200,"type":"event","fixture":0},{"after_ms":200,"type":"eose"}])),
    request(json!([]))
  ])))
  .await;
  let mut socket = relay.socket().await;
  req(&mut socket, "retire").await;
  req(&mut socket, "sibling").await;
  send(&mut socket, json!(["CLOSE", "retire"])).await;
  relay.until("CLOSE").await;
  req(&mut socket, "retire").await;
  assert_eq!(
    receive(&mut socket).await,
    json!(["EVENT", "sibling", example()["fixtures"][0]])
  );
  assert_eq!(receive(&mut socket).await, json!(["EOSE", "sibling"]));
  let records = relay.stop(false).await;
  assert_eq!(records.iter().filter(|v| v["type"] == "EVENT").count(), 1);
  assert_eq!(records.last().unwrap()["events"], 1);
  closed(&mut socket).await;
}

#[tokio::test]
async fn reconnect_reused_id_has_no_old_callbacks() {
  let mut relay = Relay::start(script(json!([
    request(json!([{"after_ms":100,"type":"event","fixture":0}])),
    request(json!([{"after_ms":200,"type":"eose"}]))
  ])))
  .await;
  let mut old = relay.socket().await;
  req(&mut old, "same").await;
  relay.until("REQ").await;
  old.close(None).await.unwrap();
  relay.until("disconnect").await;
  let mut new = relay.socket().await;
  req(&mut new, "same").await;
  assert_eq!(receive(&mut new).await, json!(["EOSE", "same"]));
  let records = relay.stop(true).await;
  assert_eq!(records.last().unwrap()["events"], 0);
  assert_eq!(records.last().unwrap()["connections"], 2);
  closed(&mut new).await;
}

#[tokio::test]
async fn script_disconnect_and_stop_with_pending_timers() {
  let mut relay = Relay::start(script(json!([
    request(json!([{"after_ms":0,"type":"disconnect"}])),
    request(json!([{"after_ms":30000,"type":"event","fixture":0}]))
  ])))
  .await;
  let mut socket = relay.socket().await;
  req(&mut socket, "drop").await;
  closed(&mut socket).await;
  assert_eq!(relay.until("disconnect").await["reason"], "script");
  let mut socket = relay.socket().await;
  req(&mut socket, "pending").await;
  relay.until("REQ").await;
  let records = relay.stop(false).await;
  assert_eq!(records.last().unwrap()["events"], 0);
  closed(&mut socket).await;
}

#[tokio::test]
async fn silence_eof_and_incomplete_handshake_stop() {
  let mut relay = Relay::start(script(json!([request(json!([]))]))).await;
  let mut socket = relay.socket().await;
  req(&mut socket, "silent").await;
  relay.until("REQ").await;
  assert!(
    timeout(Duration::from_millis(100), socket.next())
      .await
      .is_err()
  );
  assert_eq!(relay.stop(true).await.last().unwrap()["events"], 0);
  closed(&mut socket).await;
  let relay = Relay::start(example()).await;
  let _incomplete = TcpStream::connect(relay.address).await.unwrap();
  relay.stop(false).await;
}

#[tokio::test]
async fn invalid_scenarios_exit_before_ready() {
  let mut cases = Vec::new();
  let mut bad = example();
  bad["mode"] = json!("publication");
  cases.push(bad);
  let mut bad = example();
  bad["fixtures"][0]["content"] = json!("credential-secret");
  cases.push(bad);
  let mut bad = example();
  bad["requests"][0]["actions"][0]["fixture"] = json!(99);
  cases.push(bad);
  let mut bad = example();
  bad["requests"][0]["actions"][0]["after_ms"] = json!(30001);
  cases.push(bad);
  let mut bad = example();
  bad["unknown"] = json!("credential-secret");
  cases.push(bad);
  let mut bad = example();
  bad["requests"][0]["actions"][0]["unexpected"] = json!(1);
  cases.push(bad);
  let mut bad = example();
  bad["requests"][0]["actions"][0]["after_ms"] = json!(1);
  cases.push(bad);
  cases.push(json!({"oversized":"x".repeat(1_048_577)}));
  for value in cases {
    let input = Input::new(&value);
    let output = timeout(WAIT, command(&input).output())
      .await
      .unwrap()
      .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("credential-secret"));
  }
}

#[tokio::test]
async fn mismatched_req_fails_without_payload_logging() {
  let mut relay = Relay::start(example()).await;
  let mut socket = relay.socket().await;
  send(
    &mut socket,
    json!(["REQ","credential-secret",{"authors":["credential-secret"]}]),
  )
  .await;
  let _keep_stdin = relay.child.stdin.take();
  assert!(
    !timeout(WAIT, relay.child.wait())
      .await
      .unwrap()
      .unwrap()
      .success()
  );
  let shutdown = relay.until("shutdown").await;
  assert_eq!(shutdown["ok"], false);
  assert_eq!(shutdown["requests"], 0);
  assert!(
    !serde_json::to_string(&relay.records)
      .unwrap()
      .contains("credential-secret")
  );
  closed(&mut socket).await;
}

#[tokio::test]
async fn malformed_wire_is_fatal_without_echo() {
  for frame in [
    json!([]),
    json!(["EVENT", "credential-secret"]),
    json!(["CLOSE", "unknown"]),
    json!(["REQ", "x".repeat(65), {}]),
  ] {
    let mut relay = Relay::start(example()).await;
    let mut socket = relay.socket().await;
    send(&mut socket, frame).await;
    let _keep_stdin = relay.child.stdin.take();
    assert!(
      !timeout(WAIT, relay.child.wait())
        .await
        .unwrap()
        .unwrap()
        .success()
    );
    assert_eq!(relay.until("shutdown").await["ok"], false);
    assert!(
      !serde_json::to_string(&relay.records)
        .unwrap()
        .contains("credential-secret")
    );
  }
}

struct ChildExit {
  timely: bool,
  forced: bool,
  status: std::io::Result<std::process::ExitStatus>,
  wait_error: Option<String>,
  kill_error: Option<String>,
}

async fn observed_exit(child: &mut Child, budget: Duration) -> ChildExit {
  let wait_error = match timeout(budget, child.wait()).await {
    Ok(Ok(status)) => {
      return ChildExit {
        timely: true,
        forced: false,
        status: Ok(status),
        wait_error: None,
        kill_error: None,
      };
    }
    Ok(Err(error)) => error.to_string(),
    Err(_) => "original child exit deadline".to_owned(),
  };
  // Use the owned Child handle. kill awaits termination; wait also reaps when
  // the child exited between the deadline and this cleanup.
  let kill_error = child.kill().await.err().map(|error| error.to_string());
  let status = child.wait().await;
  ChildExit {
    timely: false,
    forced: true,
    status,
    wait_error: Some(wait_error),
    kill_error,
  }
}

async fn observed_drain(
  mut task: tokio::task::JoinHandle<()>,
  budget: Duration,
) -> (bool, bool, Option<String>) {
  match timeout(budget, &mut task).await {
    Ok(Ok(())) => (true, false, None),
    Ok(Err(error)) => (false, false, Some(error.to_string())),
    Err(_) => {
      task.abort();
      let error = match task.await {
        Ok(()) => None,
        Err(error) if error.is_cancelled() => None,
        Err(error) => Some(error.to_string()),
      };
      // A completion racing abort is still a failed original deadline.
      (false, true, error)
    }
  }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn forced_child_cleanup_preserves_failed_deadline() {
  let mut child = Command::new("/bin/sleep")
    .arg("60")
    .kill_on_drop(true)
    .spawn()
    .unwrap();
  let result = observed_exit(&mut child, Duration::ZERO).await;
  eprintln!(
    "forced cleanup {}",
    json!({"timely":result.timely,"forced":result.forced,"reaped":result.status.is_ok(),"kill_error":result.kill_error})
  );
  assert!(
    !result.timely,
    "forced cleanup cannot repair the original timeout"
  );
  assert!(result.forced && result.wait_error.is_some());
  assert!(result.kill_error.is_none());
  assert!(!result.status.unwrap().success());
  assert!(child.try_wait().unwrap().is_some(), "owned child reaped");
  let task = tokio::spawn(std::future::pending::<()>());
  let (natural, forced, error) = observed_drain(task, Duration::ZERO).await;
  assert!(
    !natural && forced && error.is_none(),
    "overdue drain aborted and joined without repairing deadline"
  );
}

#[tokio::test]
async fn undrained_stdout_has_bounded_failure() {
  let requests: Vec<_> = (0..16)
    .map(|_| request(json!(vec![json!({"after_ms":0,"type":"eose"}); 256])))
    .collect();
  let mut relay = Relay::start(script(json!(requests))).await;
  let mut socket = relay.socket().await;
  for n in 0..16 {
    req(&mut socket, &format!("r{n}")).await;
  }
  let drain = tokio::spawn(async move { while socket.next().await.is_some() {} });
  // Keep stdout open and unread after ready. Backlog must fail, never hang.
  let _keep_stdin = relay.child.stdin.take();
  let started = std::time::Instant::now();
  let exit = observed_exit(&mut relay.child, WAIT).await;
  let mut stderr = Vec::new();
  use tokio::io::AsyncReadExt;
  let diagnostic = timeout(
    WAIT,
    relay
      .child
      .stderr
      .take()
      .unwrap()
      .take(2049)
      .read_to_end(&mut stderr),
  )
  .await;
  let (peer_retired, peer_forced, peer_error) = observed_drain(drain, WAIT).await;
  let refused = matches!(timeout(WAIT, TcpStream::connect(relay.address)).await,
    Ok(Err(error)) if error.kind() == ErrorKind::ConnectionRefused);
  let class = match stderr.as_slice() {
    b"kili: serve: stdout backlog or writer failure\n" => "backlog",
    b"kili: serve: stdout drain timeout\n" => "drain",
    b"" => "empty",
    _ => "other",
  };
  // Record body and teardown together before any diagnostic assertion.
  eprintln!(
    "output observation {}",
    json!({
      "timely":exit.timely,"exit":exit.status.as_ref().ok().and_then(|s|s.code()),
      "forced_cleanup":exit.forced,"wait_error":exit.wait_error,"kill_error":exit.kill_error,
      "cleanup_error":exit.status.as_ref().err().map(ToString::to_string),
      "diagnostic":class,"stderr_bytes":stderr.len(),"stderr_read":matches!(diagnostic,Ok(Ok(_))),
      "peer_retired":peer_retired,"peer_forced":peer_forced,"peer_reaped":true,"peer_error":peer_error,"listener_refused":refused,
      "elapsed_ms":started.elapsed().as_millis()
    })
  );
  assert!(exit.timely, "original exit deadline");
  assert!(exit.kill_error.is_none(), "forced termination failed");
  assert_eq!(exit.status.unwrap().code(), Some(2));
  assert!(matches!(diagnostic, Ok(Ok(_))), "diagnostic read failed");
  assert!(
    peer_retired && !peer_forced && peer_error.is_none(),
    "peer did not retire naturally"
  );
  assert!(refused, "owned listener still accepts");
  assert_eq!(class, "backlog");
}

fn publication(actions: Value) -> Value {
  json!({"fixture":0,"actions":actions})
}
fn publish_script(publications: Value) -> Value {
  json!({"mode":"publication","fixtures":example()["fixtures"],"requests":[],"publications":publications})
}
fn ack(after_ms: u64, accepted: bool, message: &str) -> Value {
  json!([{"type":"ok","after_ms":after_ms,"accepted":accepted,"message":message}])
}
async fn publish(socket: &mut Socket) {
  send(socket, json!(["EVENT", example()["fixtures"][0]])).await;
}
async fn failed(relay: Relay, socket: &mut Socket) -> Vec<Value> {
  let records = protocol_failure(relay, socket).await;
  let shutdown = records.last().unwrap();
  assert_eq!(shutdown["publishes"], 0);
  assert_eq!(shutdown["acks"], 0);
  records
}
async fn protocol_failure(relay: Relay, socket: &mut Socket) -> Vec<Value> {
  protocol_rejection(relay, socket).await.0
}
async fn protocol_rejection(mut relay: Relay, socket: &mut Socket) -> (Vec<Value>, String) {
  let _keep_stdin = relay.child.stdin.take();
  assert_eq!(
    timeout(WAIT, relay.child.wait())
      .await
      .unwrap()
      .unwrap()
      .code(),
    Some(2)
  );
  let shutdown = relay.until("shutdown").await;
  assert_eq!(shutdown["ok"], false);
  use tokio::io::AsyncReadExt;
  let mut stderr = String::new();
  relay
    .child
    .stderr
    .take()
    .unwrap()
    .read_to_string(&mut stderr)
    .await
    .unwrap();
  let output = format!(
    "{}{}",
    serde_json::to_string(&relay.records).unwrap(),
    stderr
  );
  for secret in [
    "credential-secret",
    example()["fixtures"][0]["sig"].as_str().unwrap(),
    example()["fixtures"][0]["id"].as_str().unwrap(),
  ] {
    assert!(!output.contains(secret));
  }
  closed(socket).await;
  (relay.records, stderr)
}

#[tokio::test]
async fn immediate_publication_exact_transcript_repeat() {
  for _ in 0..4 {
    let relay = Relay::start(publish_script(json!([publication(ack(0, true, ""))]))).await;
    let mut socket = relay.socket().await;
    publish(&mut socket).await;
    assert_eq!(
      receive(&mut socket).await,
      json!(["OK", example()["fixtures"][0]["id"], true, ""])
    );
    let records = relay.stop(false).await;
    assert_eq!(
      &records[1..],
      [
        json!({"type":"publish","seq":2,"connection":1,"publication":1}),
        json!({"type":"OK","seq":3,"connection":1,"publication":1,"accepted":true}),
        json!({"type":"disconnect","seq":4,"connection":1,"reason":"shutdown","requests":0,"events":0,"eose":0,"publishes":1,"acks":1}),
        json!({"type":"shutdown","seq":5,"requests":0,"events":0,"eose":0,"connections":1,"ok":true,"publishes":1,"acks":1})
      ]
    );
    let output = serde_json::to_string(&records).unwrap();
    assert!(!output.contains(example()["fixtures"][0]["id"].as_str().unwrap()));
    closed(&mut socket).await;
  }
}

#[tokio::test]
async fn delayed_rejection_and_mixed_read() {
  let mut value = publish_script(json!([publication(ack(
    200,
    false,
    "blocked: credential-secret"
  ))]));
  value["requests"] = json!([request(json!([{"type":"eose","after_ms":0}]))]);
  let mut relay = Relay::start(value).await;
  let mut socket = relay.socket().await;
  publish(&mut socket).await;
  relay.until("publish").await;
  assert!(
    timeout(Duration::from_millis(50), socket.next())
      .await
      .is_err()
  );
  req(&mut socket, "read").await;
  assert_eq!(receive(&mut socket).await, json!(["EOSE", "read"]));
  assert_eq!(
    receive(&mut socket).await,
    json!([
      "OK",
      example()["fixtures"][0]["id"],
      false,
      "blocked: credential-secret"
    ])
  );
  let records = relay.stop(false).await;
  assert_eq!(records.last().unwrap()["acks"], 1);
  assert_eq!(records.last().unwrap()["requests"], 1);
  assert_eq!(records.last().unwrap()["eose"], 1);
  assert!(
    !serde_json::to_string(&records)
      .unwrap()
      .contains("credential-secret")
  );
}

#[tokio::test]
async fn publication_silence_and_disconnect_after_receipt() {
  let mut relay = Relay::start(publish_script(json!([
    publication(json!([])),
    publication(json!([{"type":"disconnect","after_ms":0}]))
  ])))
  .await;
  let mut old = relay.socket().await;
  publish(&mut old).await;
  relay.until("publish").await;
  assert!(
    timeout(Duration::from_millis(100), old.next())
      .await
      .is_err()
  );
  old.close(None).await.unwrap();
  relay.until("disconnect").await;
  let mut new = relay.socket().await;
  publish(&mut new).await;
  closed(&mut new).await;
  let receipt = relay.until("publish").await;
  assert_eq!(receipt["publication"], 2);
  let disconnected = relay.until("disconnect").await;
  assert_eq!(disconnected["reason"], "script");
  assert_eq!(disconnected["publishes"], 1);
  assert_eq!(disconnected["acks"], 0);
  let records = relay.stop(true).await;
  assert_eq!(records.last().unwrap()["publishes"], 2);
  assert_eq!(records.last().unwrap()["acks"], 0);
}

#[tokio::test]
async fn interrupted_publication_repeat_stop_and_eof() {
  for eof in [false, true, false, true] {
    let mut relay = Relay::start(publish_script(json!([publication(ack(30000, true, ""))]))).await;
    let mut socket = relay.socket().await;
    publish(&mut socket).await;
    relay.until("publish").await;
    let records = relay.stop(eof).await;
    assert_eq!(records.last().unwrap()["publishes"], 1);
    assert_eq!(records.last().unwrap()["acks"], 0);
    closed(&mut socket).await;
  }
}

#[tokio::test]
async fn publication_reconnect_has_no_stale_ack_or_retry() {
  let mut relay = Relay::start(publish_script(json!([
    publication(ack(150, true, "stale")),
    publication(ack(350, false, "new"))
  ])))
  .await;
  let mut old = relay.socket().await;
  publish(&mut old).await;
  relay.until("publish").await;
  old.close(None).await.unwrap();
  relay.until("disconnect").await;
  let mut new = relay.socket().await;
  publish(&mut new).await;
  assert_eq!(
    receive(&mut new).await,
    json!(["OK", example()["fixtures"][0]["id"], false, "new"])
  );
  assert!(
    timeout(Duration::from_millis(100), new.next())
      .await
      .is_err()
  );
  let records = relay.stop(false).await;
  assert_eq!(records.last().unwrap()["publishes"], 2);
  assert_eq!(records.last().unwrap()["acks"], 1);
  assert_eq!(
    records.iter().find(|v| v["type"] == "OK").unwrap()["publication"],
    2
  );
}

#[tokio::test]
async fn publication_mismatch_invalid_signature_and_exact_fields() {
  let original = example()["fixtures"][0].clone();
  let mut cases = Vec::new();
  for field in [
    "id",
    "pubkey",
    "created_at",
    "kind",
    "tags",
    "content",
    "sig",
  ] {
    let mut event = original.clone();
    event.as_object_mut().unwrap().remove(field);
    cases.push(json!(["EVENT", event]));
  }
  for field in ["id", "pubkey", "sig", "content"] {
    let mut event = original.clone();
    event[field] = json!("credential-secret");
    cases.push(json!(["EVENT", event]));
  }
  let mut event = original.clone();
  event["sig"] = json!("00".repeat(64));
  cases.push(json!(["EVENT", event]));
  let mut event = original.clone();
  event["credential-secret"] = json!(true);
  cases.push(json!(["EVENT", event]));
  let mut event = original.clone();
  event["tags"].as_array_mut().unwrap().reverse();
  cases.push(json!(["EVENT", event]));
  cases.push(json!(["EVENT", original, "credential-secret"]));
  for frame in cases {
    let relay = Relay::start(publish_script(json!([publication(ack(0, true, ""))]))).await;
    let mut socket = relay.socket().await;
    send(&mut socket, frame).await;
    failed(relay, &mut socket).await;
  }
  // Public Event decoder must see duplicate keys before Value discards them.
  let relay = Relay::start(publish_script(json!([publication(ack(0, true, ""))]))).await;
  let mut socket = relay.socket().await;
  let event = original.to_string();
  let raw = format!("[\"EVENT\",{{\"id\":{},{}]", original["id"], &event[1..]);
  socket.send(Message::Text(raw.into())).await.unwrap();
  failed(relay, &mut socket).await;
}

#[tokio::test]
async fn invalid_publication_scripts_fail_before_ready() {
  let valid = publish_script(json!([publication(ack(0, true, ""))]));
  let mut cases = Vec::new();
  for (field, value) in [
    ("fixture", json!(128)),
    ("unknown", json!("credential-secret")),
  ] {
    let mut bad = valid.clone();
    bad["publications"][0][field] = value;
    cases.push(bad);
  }
  for (field, value) in [
    ("after_ms", json!(30001)),
    ("type", json!("eose")),
    ("accepted", json!("yes")),
    ("message", json!("x".repeat(257))),
    ("unknown", json!(true)),
  ] {
    let mut bad = valid.clone();
    bad["publications"][0]["actions"][0][field] = value;
    cases.push(bad);
  }
  let mut bad = valid.clone();
  bad["publications"][0]["actions"] =
    json!([{"type":"disconnect","after_ms":0},{"type":"disconnect","after_ms":0}]);
  cases.push(bad);
  let mut bad = valid.clone();
  bad["publications"] = json!([]);
  cases.push(bad);
  let mut bad = valid.clone();
  bad["publications"] = json!(vec![publication(json!([])); 257]);
  cases.push(bad);
  let mut bad = example();
  bad["publications"] = json!([]);
  cases.push(bad);
  let mut bad = example();
  bad["publications"] = Value::Null;
  cases.push(bad);
  for value in cases {
    let input = Input::new(&value);
    let output = timeout(WAIT, command(&input).output())
      .await
      .unwrap()
      .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("credential-secret"));
  }
}

// MAX_KIND from the same pinned SDK verification tests. No private key.
const SECOND_FIXTURE: &str = r##"{"id":"3da61be633494aed4dbcf1ad47c83162b4a11d28f179e462e10a83c3644b9886","pubkey":"385c3a6ec0b9d57a4330dbd6284989be5bd00e41c535f9ca39b6ae7c521b81cd","created_at":1700000001,"kind":65535,"tags":[],"content":"","sig":"a895a5a7cf542664f2296d26cc2354621d78801db0aa27002fff7dc0a568490fccc669be971c8e00150a93c7d7c8298b90485e10d8b074aefca4203b62d90b63"}"##;

#[tokio::test]
async fn publication_exact_fixture_order_and_reply_matrix() {
  let second: Value = serde_json::from_str(SECOND_FIXTURE).unwrap();
  let mut value = publish_script(json!([
    publication(ack(0,false,"immediate rejection")),
    {"fixture":1,"actions":ack(100,true,"delayed acceptance")}
  ]));
  value["fixtures"]
    .as_array_mut()
    .unwrap()
    .push(second.clone());
  let relay = Relay::start(value.clone()).await;
  let mut socket = relay.socket().await;
  publish(&mut socket).await;
  assert_eq!(
    receive(&mut socket).await,
    json!([
      "OK",
      example()["fixtures"][0]["id"],
      false,
      "immediate rejection"
    ])
  );
  send(&mut socket, json!(["EVENT", second])).await;
  assert_eq!(
    receive(&mut socket).await,
    json!(["OK", second["id"], true, "delayed acceptance"])
  );
  let records = relay.stop(false).await;
  assert_eq!(records.last().unwrap()["publishes"], 2);
  assert_eq!(records.last().unwrap()["acks"], 2);

  // Both fixtures verify, but the second cannot satisfy the first expectation.
  let relay = Relay::start(value).await;
  let mut socket = relay.socket().await;
  send(&mut socket, json!(["EVENT", second])).await;
  failed(relay, &mut socket).await;

  // A valid signed event is still forbidden without a publication expectation.
  let relay = Relay::start(json!({"mode":"publication","fixtures":example()["fixtures"],"requests":[request(json!([]))],"publications":[]})).await;
  let mut socket = relay.socket().await;
  publish(&mut socket).await;
  failed(relay, &mut socket).await;
}

#[tokio::test]
async fn malformed_publication_json_and_signature_fail_before_ready() {
  for raw in [
    "{\"mode\":\"publication\",",
    "{\"mode\":\"publication\",\"credential-secret\":}",
  ] {
    let input = Input::new(&Value::Null);
    std::fs::write(&input.0, raw).unwrap();
    let output = timeout(WAIT, command(&input).output())
      .await
      .unwrap()
      .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("credential-secret"));
  }
  let mut bad = publish_script(json!([publication(ack(0, true, ""))]));
  bad["fixtures"][0]["sig"] = json!("00".repeat(64));
  let input = Input::new(&bad);
  let output = timeout(WAIT, command(&input).output())
    .await
    .unwrap()
    .unwrap();
  assert_eq!(output.status.code(), Some(2));
  assert!(output.stdout.is_empty());
}

fn capped_history() -> Value {
  serde_json::from_str(include_str!("../scenarios/capped-history.json")).unwrap()
}

// Literal oracle independent of scenario action indices and SDK matching.
const HIGH: &str = "e873c0c18af7cd56ea046516f3b299c265fc23d3e493999def36f37a1f6afb47";
const TIE_A: &str = "6a765a8c9f361e974e135f10260fe0d04d41a24d7daa8082def3d0aa9df60a1d";
const TIE_B: &str = "cb3ee08abeae68acb2e1a79a48d18a66dd6203aca81942472a25ba930e207c9e";
const MISSING: &str = "f8f4236fe1289cc11bf0870c3cb7e4de02ca90b795fdcbc32dd5c81144e165e7";

async fn replay_capped_history() -> Vec<Value> {
  let scenario = capped_history();
  let mut relay = Relay::start(scenario.clone()).await;
  let mut socket = relay.socket().await;
  let pages: &[(u64, u64, &[&str])] = &[
    (99, 104, &[HIGH, TIE_A]),
    (99, 100, &[TIE_A]),
    (99, 100, &[TIE_A, TIE_B]),
    (99, 100, &[TIE_A, TIE_B]),
    (100, 100, &[TIE_A, TIE_B, MISSING]),
  ];
  let mut expected = Vec::new();
  for (index, (since, until, ids)) in pages.iter().enumerate() {
    // Reuse only after CLOSE. Repair request is explicit, never automatic.
    send(
      &mut socket,
      json!(["REQ", "history", {
        "authors":["79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"],
        "kinds":[1], "since":since, "until":until, "limit":8
      }]),
    )
    .await;
    let request = index + 1;
    expected
      .push(json!({"type":"REQ","connection":1,"request":request,"filters":1,"events":0,"eose":0}));
    for (n, id) in ids.iter().enumerate() {
      let frame = receive(&mut socket).await;
      assert_eq!(frame[0], "EVENT");
      assert_eq!(frame[1], "history");
      assert_eq!(frame[2]["id"], *id);
      let fixture = scenario["fixtures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["id"] == *id)
        .unwrap();
      assert_eq!(frame, json!(["EVENT", "history", fixture]));
      expected.push(json!({"type":"EVENT","connection":1,"request":request,"events":n+1,"eose":0}));
    }
    assert_eq!(receive(&mut socket).await, json!(["EOSE", "history"]));
    send(&mut socket, json!(["CLOSE", "history"])).await;
    relay.until("CLOSE").await;
    for kind in ["EOSE", "CLOSE"] {
      expected
        .push(json!({"type":kind,"connection":1,"request":request,"events":ids.len(),"eose":1}));
    }
  }
  let records = relay.stop(false).await;
  closed(&mut socket).await;
  expected.push(json!({"type":"disconnect","connection":1,"requests":5,"events":10,"eose":5,"reason":"shutdown"}));
  expected
    .push(json!({"type":"shutdown","requests":5,"events":10,"eose":5,"connections":1,"ok":true}));
  for (i, record) in expected.iter_mut().enumerate() {
    record["seq"] = json!(i + 2);
  }
  assert_eq!(&records[1..], expected);
  records[1..].to_vec()
}

#[tokio::test]
async fn changing_page_caps_exact_transcript_repeat() {
  let first = replay_capped_history().await;
  assert_eq!(replay_capped_history().await, first);
}

#[tokio::test]
async fn immediate_read_interrupted_publication_repeat() {
  let value: Value =
    serde_json::from_str(include_str!("../scenarios/read-interrupted-publish.json")).unwrap();
  // Same checked-in script for each run. Stop and EOF must yield identical observations.
  let mut previous = None;
  for eof in [false, true, false, true] {
    let mut relay = Relay::start(value.clone()).await;
    let mut socket = relay.socket().await;
    req(&mut socket, "read").await;
    assert_eq!(
      receive(&mut socket).await,
      json!(["EVENT", "read", example()["fixtures"][0]])
    );
    assert_eq!(receive(&mut socket).await, json!(["EOSE", "read"]));
    send(&mut socket, json!(["CLOSE", "read"])).await;
    relay.until("CLOSE").await;
    publish(&mut socket).await;
    relay.until("publish").await;
    let records = relay.stop(eof).await;
    closed(&mut socket).await;
    assert_eq!(
      &records[1..],
      [
        json!({"type":"REQ","seq":2,"connection":1,"request":1,"filters":1,"events":0,"eose":0}),
        json!({"type":"EVENT","seq":3,"connection":1,"request":1,"events":1,"eose":0}),
        json!({"type":"EOSE","seq":4,"connection":1,"request":1,"events":1,"eose":1}),
        json!({"type":"CLOSE","seq":5,"connection":1,"request":1,"events":1,"eose":1}),
        json!({"type":"publish","seq":6,"connection":1,"publication":1}),
        json!({"type":"disconnect","seq":7,"connection":1,"reason":"shutdown","requests":1,"events":1,"eose":1,"publishes":1,"acks":0}),
        json!({"type":"shutdown","seq":8,"requests":1,"events":1,"eose":1,"connections":1,"ok":true,"publishes":1,"acks":0})
      ]
    );
    let observations = records[1..].to_vec();
    if let Some(ref prior) = previous {
      assert_eq!(&observations, prior);
    }
    previous = Some(observations);
  }
}

// Raw bytes retain repeated keys, including decoded-equivalent escaped names.
const REPEATED_FILTERS: &[&str] = &[
  r#"{"kinds":[2],"kinds":[1]}"#,
  r#"{"limit":0,"\u006cimit":1}"#,
  r#"{"authors":[],"authors":null}"#,
  r##"{"#p":[],"\u0023p":[]}"##,
  r#"{"&t":[],"\u0026t":[]}"#,
];

fn two_filter_script(second: &str) -> String {
  format!(
    r#"{{"mode":"ordered_reads","fixtures":{},"requests":[{{"filters":[{{}},{second}],"actions":[{{"type":"event","fixture":0,"after_ms":0}},{{"type":"eose","after_ms":0}}]}}]}}"#,
    example()["fixtures"]
  )
}

#[tokio::test]
async fn raw_duplicate_filters_fail_before_ready() {
  for filter in REPEATED_FILTERS {
    let raw = two_filter_script(filter);
    let input = Input::raw(raw.as_bytes());
    let output = timeout(WAIT, command(&input).output())
      .await
      .unwrap()
      .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"kili: serve: invalid scenario JSON\n");
  }
}

#[tokio::test]
async fn raw_duplicate_wire_filters_fail_without_delivery() {
  for filter in REPEATED_FILTERS {
    // Last-value-wins decoding would match this valid scenario and deliver a fixture.
    let second: Value = serde_json::from_str(filter).unwrap();
    let value: Value = serde_json::from_str(&two_filter_script(&second.to_string())).unwrap();
    // Positive control proves scenario readiness, filter match and delivery.
    let control = Relay::start(value.clone()).await;
    let mut socket = control.socket().await;
    send(&mut socket, json!(["REQ", "control", {}, second])).await;
    assert_eq!(
      receive(&mut socket).await,
      json!(["EVENT", "control", example()["fixtures"][0]])
    );
    assert_eq!(receive(&mut socket).await, json!(["EOSE", "control"]));
    control.stop(false).await;
    closed(&mut socket).await;

    let relay = Relay::start(value).await;
    let address = relay.address;
    let mut socket = relay.socket().await;
    let raw = format!(r#"["REQ","credential-secret",{{}},{filter}]"#);
    timeout(WAIT, socket.send(Message::Text(raw.into())))
      .await
      .unwrap()
      .unwrap();
    let (records, stderr) = protocol_rejection(relay, &mut socket).await;
    assert_eq!(stderr, "kili: serve: invalid client JSON\n");
    let shutdown = records.last().unwrap();
    assert_eq!(shutdown["requests"], 0);
    assert_eq!(shutdown["events"], 0);
    assert_eq!(shutdown["eose"], 0);
    assert!(
      !records
        .iter()
        .any(|record| record["type"] == "REQ" || record["type"] == "EVENT")
    );
    assert_eq!(
      timeout(WAIT, TcpStream::connect(address))
        .await
        .unwrap()
        .unwrap_err()
        .kind(),
      ErrorKind::ConnectionRefused
    );
  }
}

#[tokio::test]
async fn silent_publication_keeps_sibling_progress_and_retires_delayed_ack() {
  let mut value = publish_script(json!([
    publication(json!([])),
    publication(ack(150, true, "retired")),
    publication(ack(0, false, "fresh"))
  ]));
  value["requests"] = json!([
    request(json!([{"type":"event","fixture":0,"after_ms":0},{"type":"eose","after_ms":0}])),
    request(json!([{"type":"eose","after_ms":350}]))
  ]);
  let mut relay = Relay::start(value).await;
  let mut old = relay.socket().await;
  publish(&mut old).await;
  assert_eq!(relay.until("publish").await["publication"], 1);
  req(&mut old, "sibling").await;
  assert_eq!(
    receive(&mut old).await,
    json!(["EVENT", "sibling", example()["fixtures"][0]])
  );
  assert_eq!(receive(&mut old).await, json!(["EOSE", "sibling"]));
  // Read completion is an independent progress witness while publication stays silent.
  assert_eq!(relay.until("EOSE").await["request"], 1);
  publish(&mut old).await;
  assert_eq!(relay.until("publish").await["publication"], 2);
  old.close(None).await.unwrap();
  let disconnected = relay.until("disconnect").await;
  assert_eq!(disconnected["publishes"], 2);
  assert_eq!(disconnected["acks"], 0);
  let mut fresh = relay.socket().await;
  req(&mut fresh, "sibling").await;
  // Cross the retired ACK deadline using a real wire reply, not a sleep-only check.
  assert_eq!(receive(&mut fresh).await, json!(["EOSE", "sibling"]));
  publish(&mut fresh).await;
  assert_eq!(
    receive(&mut fresh).await,
    json!(["OK", example()["fixtures"][0]["id"], false, "fresh"])
  );
  let records = relay.stop(false).await;
  let shutdown = records.last().unwrap();
  assert_eq!(shutdown["publishes"], 3);
  assert_eq!(shutdown["acks"], 1);
  assert_eq!(shutdown["events"], 1);
  assert_eq!(shutdown["eose"], 2);
  let acks: Vec<_> = records.iter().filter(|r| r["type"] == "OK").collect();
  assert_eq!(acks.len(), 1);
  assert_eq!(acks[0]["publication"], 3);
  closed(&mut fresh).await;
}

#[tokio::test]
async fn invalid_serve_arguments_fail_before_ready() {
  for args in [
    &[][..],
    &["--scenario"],
    &["--scenario", "--help"],
    &["--network", "lab.toml"],
    &[
      "--scenario",
      "relay/scenarios/read.json",
      "--scenario",
      "other",
    ],
    &[
      "--scenario",
      "relay/scenarios/read.json",
      "--bind",
      "0.0.0.0",
    ],
  ] {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kili"));
    command
      .arg("serve")
      .args(args)
      .stdin(Stdio::piped())
      .kill_on_drop(true);
    let output = timeout(WAIT, command.output()).await.unwrap().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected serve --scenario PATH"));
  }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn failed_ready_write_exits_with_stdin_open() {
  let input = Input::new(&example());
  let mut child = command(&input)
    .stdout(
      std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap(),
    )
    .spawn()
    .unwrap();
  let _keep_open = child.stdin.take().unwrap();
  let output = timeout(WAIT, child.wait_with_output())
    .await
    .expect("ready write failed with stdin open")
    .unwrap();
  assert_eq!(output.status.code(), Some(2));
  assert_eq!(output.stderr, b"kili: serve: stdout unavailable\n");
}
