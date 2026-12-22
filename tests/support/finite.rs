use super::*;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout};
const WAIT: Duration = Duration::from_secs(4);
static CASES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
fn articles() -> Value {
    serde_json::from_str(include_str!("../../fixtures/finite-articles.json")).unwrap()
}
fn profiles() -> Value {
    serde_json::from_str(include_str!("../../fixtures/finite-profiles.json")).unwrap()
}
fn selected_filter() -> Value {
    json!({"authors":[AUTHOR],"kinds":[30023],"limit":2,"since":0,"until":1700003215u64,"#d":["article-one"]})
}
fn selectors(verb: &str) -> Vec<String> {
    [
        verb,
        "--author",
        AUTHOR,
        "--kind",
        "30023",
        "--limit",
        "2",
        "--since",
        "0",
        "--until",
        "1700003215",
        "--tag",
        "d",
        "article-one",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}
fn network_args(verb: &str, urls: &[String]) -> Vec<String> {
    let mut a = selectors(verb);
    a.extend(["--timeout-ms".into(), "1000".into()]);
    a.extend_from_slice(urls);
    a
}
struct Input(PathBuf);
impl Input {
    fn new(value: Value) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "finite-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&p, value.to_string()).unwrap();
        Self(p)
    }
}
impl Drop for Input {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
struct Peer {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    url: String,
    records: Vec<Value>,
    _input: Input,
}
impl Peer {
    async fn start(filter: Value, mut fixtures: Vec<Value>, actions: Value) -> Self {
        // The scripted relay requires a nonempty fixture pool even when no
        // action emits an event. Keep the silent/empty wire behavior unchanged.
        if fixtures.is_empty() {
            fixtures.push(articles()["old"].clone());
        }
        let input = Input::new(
            json!({"mode":"ordered_reads","fixtures":fixtures,"requests":[{"filters":[filter],"actions":actions}]}),
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_kili"))
            .args(["serve", "--scenario", input.0.to_str().unwrap()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready: Value = serde_json::from_str(
            &timeout(WAIT, lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .expect("relay ready"),
        )
        .unwrap();
        assert_eq!(ready["type"], "ready");
        let url = ready["url"].as_str().unwrap().to_owned();
        Self {
            child,
            lines,
            url,
            records: vec![ready],
            _input: input,
        }
    }
    async fn through(&mut self, kind: &str) -> bool {
        while let Some(line) = self.lines.next_line().await.unwrap() {
            let row: Value = serde_json::from_str(&line).unwrap();
            let found = row["type"] == kind;
            self.records.push(row);
            if found {
                return true;
            }
        }
        false
    }
    async fn stop(mut self, contact: bool) -> Vec<Value> {
        let observed = if contact {
            Some(
                timeout(WAIT, async {
                    loop {
                        let line = self
                            .lines
                            .next_line()
                            .await
                            .map_err(|e| e.to_string())?
                            .ok_or_else(|| "EOF before peer disconnect".to_owned())?;
                        let row: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
                        let done = row["type"] == "disconnect";
                        self.records.push(row.clone());
                        if done {
                            return Ok::<Value, String>(row);
                        }
                    }
                })
                .await,
            )
        } else {
            None
        };
        let before_stop = self.records.len();
        if let Some(mut input) = self.child.stdin.take() {
            let _ = input.write_all(b"stop\n").await;
        }
        let status = timeout(WAIT, self.child.wait())
            .await
            .expect("relay retirement")
            .unwrap();
        while let Some(line) = timeout(WAIT, self.lines.next_line())
            .await
            .unwrap()
            .unwrap()
        {
            self.records.push(serde_json::from_str(&line).unwrap());
        }
        let mut err = Vec::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_end(&mut err)
            .await
            .unwrap();
        assert!(
            status.success(),
            "{}: {}",
            self.url,
            String::from_utf8_lossy(&err)
        );
        assert!(err.is_empty());
        if let Some(observed) = observed {
            let row = observed
                .expect("disconnect deadline before stop")
                .expect("disconnect evidence before stop");
            assert_eq!(row["reason"], "peer", "{row}");
            assert!(
                self.records[before_stop..]
                    .iter()
                    .all(|row| row["type"] == "shutdown"),
                "late peer records: {:?}",
                &self.records[before_stop..]
            );
        }
        self.records
    }
}
fn closed(records: &[Value], connections: u64) {
    let shutdown = records.iter().find(|r| r["type"] == "shutdown").unwrap();
    assert_eq!(shutdown["ok"], true);
    assert_eq!(shutdown["connections"], connections);
    assert_eq!(shutdown["requests"], connections);
    assert_eq!(
        records.iter().filter(|r| r["type"] == "CLOSE").count() as u64,
        connections,
        "{records:?}"
    );
    assert_eq!(
        records.iter().filter(|r| r["type"] == "disconnect").count() as u64,
        connections,
        "{records:?}"
    );
}
async fn held(a: &[String]) -> std::process::Output {
    let mut child = command(a).stdin(Stdio::piped()).spawn().unwrap();
    let _input = child.stdin.take().unwrap();
    timeout(WAIT, child.wait_with_output())
        .await
        .unwrap()
        .unwrap()
}
async fn example(verb: &str, author: &str, url: &str) -> std::process::Output {
    let help = held(&[verb.into(), "--help".into()]).await;
    assert_eq!(help.status.code(), Some(0));
    let text = String::from_utf8(help.stdout).unwrap();
    let examples: Vec<_> = text
        .split("Examples:\n")
        .nth(1)
        .unwrap()
        .split("\nExit status:")
        .next()
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("  kili "))
        .collect();
    assert_eq!(examples.len(), 1, "execute every new help example");
    let mut cmd = Command::new("sh");
    cmd.args(["-c", &format!("exec \"$CLI\" {}", examples[0])])
        .env("CLI", env!("CARGO_BIN_EXE_kili"))
        .env("AUTHOR", author)
        .env("RELAY", url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().unwrap();
    let _input = child.stdin.take().unwrap();
    timeout(WAIT, child.wait_with_output())
        .await
        .unwrap()
        .unwrap()
}
fn rows(out: &std::process::Output) -> Vec<Value> {
    String::from_utf8(out.stdout.clone())
        .unwrap()
        .lines()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect()
}
#[tokio::test]
async fn selector_literals_and_precontact_refusals() {
    let _lease = CASES.lock().await;
    let sentinel = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", sentinel.local_addr().unwrap());
    let out = example("filter", AUTHOR, &url).await;
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        selected_filter()
    );
    for verb in ["filter", "fetch", "count", "profile"] {
        let out = held(&[verb.into(), "--help".into()]).await;
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stderr.is_empty());
        let text = String::from_utf8(out.stdout).unwrap();
        if verb == "fetch" {
            assert!(text.contains("--replies-to ROOT_HEX") && text.contains("thread inspect"));
            for field in ["sources", "retention_uncertain", "exit 1", "docs/req.md"] {
                assert!(text.contains(field), "missing fetch guidance for {field}");
            }
        }
        for part in ["Usage:", "Inputs and limits:", "Examples:", "Exit status:"] {
            assert!(text.contains(part), "{verb}: {part}");
        }
        let mut invalid = if verb == "profile" {
            vec![
                verb.into(),
                "--author".into(),
                AUTHOR.into(),
                "--timeout-ms".into(),
                "1000".into(),
                url.clone(),
            ]
        } else if verb == "filter" {
            selectors(verb)
        } else {
            network_args(verb, std::slice::from_ref(&url))
        };
        invalid.extend(["--tag".into(), "t".into(), "again".into()]);
        let out = held(&invalid).await;
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
    for extra in [
        vec!["--live"],
        vec!["--checkpoint-in", "missing"],
        vec!["--until", "-1"],
        vec!["--tag", "d", ""],
    ] {
        let mut a = network_args("fetch", std::slice::from_ref(&url));
        a.extend(extra.into_iter().map(str::to_owned));
        let out = held(&a).await;
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
    assert!(
        timeout(Duration::from_millis(30), sentinel.accept())
            .await
            .is_err()
    );
    #[cfg(target_os = "linux")]
    {
        let out = timeout(
            WAIT,
            command(&selectors("filter"))
                .stdout(fs::File::options().write(true).open("/dev/full").unwrap())
                .spawn()
                .unwrap()
                .wait_with_output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(out.status.code(), Some(1));
    }
}
#[tokio::test]
async fn replies_to_fetches_cross_author_candidates_and_closes() {
    let _lease = CASES.lock().await;
    let notes: Value = serde_json::from_str(include_str!("conversation/events.json")).unwrap();
    let root = notes["root"]["id"].as_str().unwrap();
    let peer = Peer::start(
        json!({"kinds":[1],"#e":[root],"limit":2}),
        vec![notes["direct"].clone(), notes["nested"].clone()],
        json!([
            {"after_ms":0,"type":"event","fixture":0},
            {"after_ms":0,"type":"event","fixture":1},
            {"after_ms":0,"type":"eose"}
        ]),
    )
    .await;
    let url = peer.url.clone();
    let args = [
        "fetch",
        "--replies-to",
        root,
        "--limit",
        "2",
        "--timeout-ms",
        "1000",
        &url,
    ];
    let out = held(&args.map(str::to_owned)).await;
    let records = peer.stop(out.status.success()).await;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    closed(&records, 1);
    let data = rows(&out);
    assert_eq!(data.len(), 3);
    for (row, key) in data.iter().zip(["nested", "direct"]) {
        assert_eq!(
            row,
            &json!({"type":"event","event":notes[key],"sources":[url]})
        );
    }
    assert_eq!(data[2]["relay"], url);
    assert_eq!(data[2]["accepted"], 2);
    assert_eq!(data[2]["end"], "eose");
    assert_eq!(data[2]["clean"], true);
}

#[tokio::test]
async fn replies_to_rejects_unbounded_or_mixed_selectors_before_contact() {
    let _lease = CASES.lock().await;
    let sentinel = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", sentinel.local_addr().unwrap());
    let base = [
        "fetch",
        "--replies-to",
        AUTHOR,
        "--limit",
        "1",
        "--timeout-ms",
        "250",
        &url,
    ]
    .map(str::to_owned);
    let mut invalid = Vec::new();
    for root in [
        String::new(),
        AUTHOR[1..].to_owned(),
        format!("{AUTHOR}0"),
        AUTHOR.to_uppercase(),
        "x".repeat(64),
    ] {
        let mut args = base.to_vec();
        args[2] = root;
        invalid.push(args);
    }
    for selector in [
        vec!["--author", AUTHOR],
        vec!["--kind", "1"],
        vec!["--tag", "e", AUTHOR],
        vec!["--since", "0"],
        vec!["--until", "1"],
        vec!["--replies-to", AUTHOR],
        vec!["--live"],
    ] {
        let mut args = base.to_vec();
        args.extend(selector.into_iter().map(str::to_owned));
        invalid.push(args);
    }
    for range in [1..3, 3..5, 5..7] {
        let mut args = base.to_vec();
        args.drain(range);
        invalid.push(args);
    }
    for args in invalid {
        let out = held(&args).await;
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty());
    }
    assert!(
        timeout(Duration::from_millis(30), sentinel.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn scripted_fetch_count_partial_empty_and_help_examples() {
    let _lease = CASES.lock().await;
    let a = articles();
    for verb in ["fetch", "count"] {
        let peer = Peer::start(selected_filter(),vec![a["old"].clone(),a["new"].clone(),a["tie"].clone()],json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"event","fixture":1},{"after_ms":0,"type":"event","fixture":1},{"after_ms":0,"type":"event","fixture":2},{"after_ms":0,"type":"eose"}])).await;
        let url = peer.url.clone();
        let out = example(verb, AUTHOR, &url).await;
        let records = peer.stop(true).await;
        closed(&records, 1);
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stderr.is_empty());
        let data = rows(&out);
        if verb == "count" {
            assert_eq!(
                data[0],
                json!({"type":"count","count":2,"limit":2,"coverage":"unknown"})
            );
            assert_eq!(data.len(), 2);
        } else {
            assert_eq!(data.len(), 3);
            assert_eq!(data[0]["event"], a["new"]);
            assert_eq!(data[1]["event"], a["tie"]);
            for row in &data[..2] {
                assert_eq!(row["sources"], json!([url]));
            }
        }
        let report = data.last().unwrap();
        assert_eq!(report["relay"], url);
        assert_eq!(report["accepted"], 4);
        assert_eq!(report["clean"], true);
    }
    let left = Peer::start(selected_filter(), vec![a["old"].clone(), a["new"].clone()], json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"event","fixture":1},{"after_ms":0,"type":"eose"}])).await;
    let right = Peer::start(selected_filter(), vec![a["new"].clone(), a["tie"].clone()], json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"event","fixture":1},{"after_ms":0,"type":"eose"}])).await;
    let urls = vec![left.url.clone(), right.url.clone()];
    let out = held(&network_args("count", &urls)).await;
    closed(&left.stop(true).await, 1);
    closed(&right.stop(true).await, 1);
    assert_eq!(out.status.code(), Some(0));
    let data = rows(&out);
    assert_eq!(data.len(), 3);
    assert_eq!(
        data[0],
        json!({"type":"count","count":2,"limit":2,"coverage":"unknown"})
    );
    for (row, url) in data[1..].iter().zip(&urls) {
        assert_eq!(row["relay"], *url);
        assert_eq!(row["accepted"], 2);
        assert_eq!(row["clean"], true);
    }
    for verb in ["fetch", "count"] {
        let mut peers = Vec::new();
        for _ in 0..2 {
            peers.push(Peer::start(selected_filter(), vec![a["new"].clone()], json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"eose"}])).await);
        }
        let urls: Vec<_> = peers.iter().map(|p| p.url.clone()).collect();
        let out = held(&network_args(verb, &urls)).await;
        for peer in peers {
            closed(&peer.stop(true).await, 1);
        }
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stderr.is_empty());
        let data = rows(&out);
        assert_eq!(data.len(), 3);
        if verb == "count" {
            assert_eq!(
                data[0],
                json!({"type":"count","count":1,"limit":2,"coverage":"unknown"})
            );
        } else {
            assert_eq!(data[0]["event"], a["new"]);
            let mut sources: Vec<String> =
                serde_json::from_value(data[0]["sources"].clone()).unwrap();
            let mut expected = urls.clone();
            sources.sort();
            expected.sort();
            assert_eq!(sources, expected);
        }
        for (row, url) in data[1..].iter().zip(&urls) {
            assert_eq!(row["relay"], *url);
            assert_eq!(row["accepted"], 2);
            assert_eq!(row["clean"], true);
        }
    }
    let first = Peer::start(
        selected_filter(),
        vec![a["new"].clone()],
        json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"eose"}]),
    )
    .await;
    let silent = Peer::start(selected_filter(), vec![], json!([])).await;
    let urls = vec![first.url.clone(), silent.url.clone()];
    let out = held(&network_args("count", &urls)).await;
    let r0 = first.stop(true).await;
    let r1 = silent.stop(true).await;
    closed(&r0, 1);
    closed(&r1, 1);
    let data = rows(&out);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        data[0],
        json!({"type":"count","count":1,"limit":2,"coverage":"unknown"})
    );
    assert_eq!(data[1]["relay"], urls[0]);
    assert_eq!(data[1]["clean"], true);
    assert_eq!(data[2]["relay"], urls[1]);
    assert_eq!(data[2]["end"], "timeout");
    assert_eq!(data[2]["clean"], false);
    let empty = Peer::start(
        selected_filter(),
        vec![],
        json!([{"after_ms":0,"type":"eose"}]),
    )
    .await;
    let out = held(&network_args("count", std::slice::from_ref(&empty.url))).await;
    closed(&empty.stop(true).await, 1);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        rows(&out)[0],
        json!({"type":"count","count":0,"limit":2,"coverage":"unknown"})
    );
    let empty_filter = json!({"authors":[AUTHOR],"kinds":[30023],"limit":2,"since":0,"until":1700003215u64,"#d":[""]});
    let empty_d = Peer::start(
        empty_filter,
        vec![a["empty"].clone()],
        json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"eose"}]),
    )
    .await;
    let mut args = network_args("fetch", std::slice::from_ref(&empty_d.url));
    let tag = args.iter().position(|s| s == "--tag").unwrap();
    args[tag + 2] = "".into();
    let out = held(&args).await;
    closed(&empty_d.stop(true).await, 1);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(rows(&out)[0]["event"], a["empty"]);
}
#[tokio::test]
async fn profiles_current_sources_tie_and_clean_miss() {
    let _lease = CASES.lock().await;
    let p = profiles();
    let author = p["new"]["pubkey"].as_str().unwrap();
    for malformed in [false, true] {
        let f = json!({"authors":[author],"kinds":[0],"limit":1});
        let first=Peer::start(f.clone(),vec![p["new"].clone(),p["old"].clone()],json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"event","fixture":1},{"after_ms":0,"type":"eose"}])).await;
        let winner = if malformed {
            &p["malformed"]
        } else {
            &p["tie"]
        };
        let second = Peer::start(
            f,
            vec![winner.clone()],
            json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"eose"}]),
        )
        .await;
        let urls = [first.url.clone(), second.url.clone()];
        let a = [
            "profile",
            "--author",
            author,
            "--timeout-ms",
            "1000",
            &urls[0],
            &urls[1],
        ]
        .map(str::to_owned);
        let out = held(&a).await;
        closed(&first.stop(true).await, 1);
        closed(&second.stop(true).await, 1);
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stderr.is_empty());
        let data = rows(&out);
        assert_eq!(data.len(), 3);
        assert_eq!(
            data[0]["event"],
            p[if malformed { "malformed" } else { "new" }]
        );
        assert_eq!(data[0]["sources"], json!([urls[usize::from(malformed)]]));
        assert_eq!(data[1]["relay"], urls[0]);
        assert_eq!(data[2]["relay"], urls[1]);
    }
    let demonstration = Peer::start(
        json!({"authors":[author],"kinds":[0],"limit":1}),
        vec![p["malformed"].clone()],
        json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"eose"}]),
    )
    .await;
    let url = demonstration.url.clone();
    let out = example("profile", author, &url).await;
    closed(&demonstration.stop(true).await, 1);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(rows(&out)[0]["event"], p["malformed"]);
    let author = p["other"]["pubkey"].as_str().unwrap();
    let empty = Peer::start(
        json!({"authors":[author],"kinds":[0],"limit":1}),
        vec![],
        json!([{"after_ms":0,"type":"eose"}]),
    )
    .await;
    let a = [
        "profile",
        "--author",
        author,
        "--timeout-ms",
        "1000",
        &empty.url,
    ]
    .map(str::to_owned);
    let out = held(&a).await;
    closed(&empty.stop(true).await, 1);
    assert_eq!(out.status.code(), Some(0));
    let data = rows(&out);
    assert_eq!(data.len(), 1);
    assert_eq!(data[0]["type"], "relay");
    assert_eq!(data[0]["clean"], true);
}
#[tokio::test]
async fn exact_req_shape_and_dirty_local_admission() {
    let _lease = CASES.lock().await;
    let a = articles();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let peer = async {
        let (stream, remote) = listener.accept().await.unwrap();
        let local = stream.local_addr().unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let req: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(
            req.as_array().unwrap().len(),
            3,
            "local={local} remote={remote}"
        );
        assert_eq!(req[0], "REQ");
        assert!(req[1].is_string());
        assert_eq!(req[2], selected_filter());
        let mut forged = a["old"].clone();
        forged["sig"] = json!("0".repeat(128));
        for event in [&a["new"], &a["other"], &forged] {
            ws.send(Message::text(json!(["EVENT", req[1], event]).to_string()))
                .await
                .unwrap();
        }
        ws.send(Message::text(json!(["EOSE", req[1]]).to_string()))
            .await
            .unwrap();
        let mut closes = 0;
        while let Some(frame) = ws.next().await {
            match frame {
                Ok(Message::Text(t)) => {
                    let row: Value = serde_json::from_str(&t).unwrap();
                    assert_eq!(row, json!(["CLOSE", req[1]]));
                    closes += 1;
                }
                Ok(Message::Close(_)) => {
                    let _ = ws.close(None).await;
                    break;
                }
                Err(_) => break,
                _ => {}
            }
        }
        closes
    };
    let arguments = network_args("count", std::slice::from_ref(&url));
    let caller = held(&arguments);
    let (out, closes) = timeout(WAIT, async { tokio::join!(caller, peer) })
        .await
        .unwrap();
    assert_eq!(closes, 1);
    assert_eq!(out.status.code(), Some(1));
    let data = rows(&out);
    assert_eq!(
        data[0],
        json!({"type":"count","count":1,"limit":2,"coverage":"unknown"})
    );
    assert_eq!(data[1]["accepted"], 1);
    assert_eq!(data[1]["invalid"], 1);
    assert_eq!(data[1]["unmatched"], 1);
    assert_eq!(data[1]["clean"], false);
    assert!(
        timeout(Duration::from_millis(30), listener.accept())
            .await
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn output_failure_and_owned_sigint_retire_transport() {
    use std::os::unix::process::ExitStatusExt;
    let _lease = CASES.lock().await;
    let a = articles();
    let first = Peer::start(
        selected_filter(),
        vec![a["new"].clone()],
        json!([{"after_ms":0,"type":"event","fixture":0},{"after_ms":0,"type":"eose"}]),
    )
    .await;
    let out = timeout(
        WAIT,
        command(&network_args("fetch", std::slice::from_ref(&first.url)))
            .stdout(fs::File::options().write(true).open("/dev/full").unwrap())
            .spawn()
            .unwrap()
            .wait_with_output(),
    )
    .await
    .unwrap()
    .unwrap();
    let records = first.stop(true).await;
    closed(&records, 1);
    assert_eq!(out.status.code(), Some(1));
    let mut peer = Peer::start(selected_filter(), vec![], json!([])).await;
    let mut args = network_args("count", std::slice::from_ref(&peer.url));
    let at = args.iter().position(|s| s == "--timeout-ms").unwrap();
    args[at + 1] = "60000".into();
    let mut actor = Command::new("python3")
        .args([
            "-B",
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/finite_actor.py"),
            env!("CARGO_BIN_EXE_kili"),
        ])
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut control = Some(actor.stdin.take().unwrap());
    control.as_mut().unwrap().write_all(b"G").await.unwrap();
    let seen = timeout(WAIT, peer.through("REQ")).await.unwrap_or(false);
    if seen {
        let _ = control.as_mut().unwrap().write_all(b"I").await;
    }
    let status = timeout(WAIT, actor.wait()).await;
    let timely = status.is_ok();
    let status = match status {
        Ok(v) => v.unwrap(),
        Err(_) => {
            drop(control.take());
            timeout(WAIT, actor.wait()).await.unwrap().unwrap()
        }
    };
    let mut stdout = Vec::new();
    actor
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .await
        .unwrap();
    let mut stderr = Vec::new();
    actor
        .stderr
        .take()
        .unwrap()
        .read_to_end(&mut stderr)
        .await
        .unwrap();
    drop(control);
    let records = peer.stop(seen).await;
    assert!(seen, "actual REQ not witnessed");
    assert!(timely, "CLI did not retire on SIGINT");
    assert_eq!(status.signal(), Some(9));
    assert!(stderr.is_empty());
    let result: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(result["exit"], 1);
    assert_eq!(result["stdout"], "");
    assert!(
        result["stderr"]
            .as_str()
            .unwrap()
            .contains("interrupted; requests stopped")
    );
    let shutdown = records.iter().find(|r| r["type"] == "shutdown").unwrap();
    assert_eq!(shutdown["connections"], 1);
    assert_eq!(shutdown["requests"], 1);
    assert_eq!(
        records.iter().filter(|r| r["type"] == "disconnect").count(),
        1
    );
    assert!(
        records.iter().filter(|r| r["type"] == "CLOSE").count() <= 1,
        "no duplicate cancellation close"
    );
}
