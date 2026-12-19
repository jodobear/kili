//! One consumed execution claim, host-owned pipe exchange, then G3 delivery.
use super::*;
use std::os::fd::AsFd;
use tokio::{
    io::AsyncWriteExt,
    net::unix::pipe,
    time::{Duration, Instant},
};
const WIRE_LIMIT: usize = 131072;
#[derive(Clone)]
pub(super) struct Grant {
    pub key: String,
    pub correlation: String,
    pub timeout: u64,
}
#[derive(Clone)]
pub(super) struct Status {
    signer: String,
    error: Option<String>,
}
impl Default for Status {
    fn default() -> Self {
        Self {
            signer: "unrequested".into(),
            error: None,
        }
    }
}
pub(super) fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
// Syntax belongs to serde_json. This additional scan rejects duplicate decoded
// member names at every object depth, including escaped aliases.
pub(super) fn strict(bytes: &[u8]) -> Result<Value> {
    let value = serde_json::from_slice(bytes).map_err(|_| "invalid-signer-response")?;
    let mut stack: Vec<Option<std::collections::BTreeSet<String>>> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => stack.push(Some(Default::default())),
            b'[' => stack.push(None),
            b'}' | b']' => {
                stack.pop();
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                let mut next = i + 1;
                while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                    next += 1;
                }
                if bytes.get(next) == Some(&b':') {
                    let key: String = serde_json::from_slice(&bytes[start..=i])
                        .map_err(|_| "invalid-signer-response")?;
                    if !stack
                        .last_mut()
                        .and_then(Option::as_mut)
                        .ok_or("invalid-signer-response")?
                        .insert(key)
                    {
                        return Err("invalid-signer-response");
                    }
                }
            }
            _ => (),
        }
        i += 1;
    }
    Ok(value)
}
fn originals(event: &Event) -> Value {
    json!({"pubkey":event.pubkey,"created_at":event.created_at,"kind":event.kind,"tags":event.tags,"content":event.content})
}
pub(super) fn draft(bytes: &[u8]) -> Result<Event> {
    if bytes.len() > LIMIT {
        return Err("too-large");
    }
    let mut value = strict(bytes).map_err(|_| "invalid-event")?;
    let obj = value.as_object_mut().ok_or("invalid-event")?;
    if obj.len() != 5
        || obj
            .keys()
            .any(|k| !["pubkey", "created_at", "kind", "tags", "content"].contains(&k.as_str()))
    {
        return Err("invalid-event");
    }
    let typed: nostr::event::UnsignedEvent =
        serde_json::from_value(value.clone()).map_err(|_| "invalid-event")?;
    let key = value["pubkey"].as_str().ok_or("invalid-event")?;
    if !hex(key) || typed.pubkey.xonly().is_err() {
        return Err("invalid-event");
    }
    value["id"] = json!(typed.compute_id().to_hex());
    value["sig"] = json!("0".repeat(128));
    let event = crate::event::parse(&serde_json::to_vec(&value).map_err(|_| "invalid-event")?)
        .map_err(|_| "invalid-event")?;
    if event.tags.iter().any(Vec::is_empty) {
        return Err("invalid-event");
    }
    if ClientMessage::Event(event.clone())
        .to_json()
        .map_err(|_| "invalid-event")?
        .len()
        > LIMIT
    {
        return Err("too-large");
    }
    Ok(event)
}
pub(super) fn encode(job: &Job) -> Result<Vec<u8>> {
    let status = job.deferred.as_ref().ok_or("storage-failed")?;
    serde_json::to_vec(&json!([
        4,
        job.due,
        job.expires,
        job.relays,
        job.state,
        originals(&job.event),
        job.event.id,
        status.signer,
        status.error,
        job.attempts.as_ref().map(|a| a
            .iter()
            .map(|a| (&a.outcome, &a.message))
            .collect::<Vec<_>>()),
        if status.signer == "signed" {
            json!(job.event)
        } else {
            Value::Null
        }
    ]))
    .map_err(|_| "storage-failed")
}

pub(super) fn decode(a: &[Value]) -> Result<Job> {
    if a.len() != 11 {
        return Err("invalid-job");
    }
    let due = a[1].as_u64().ok_or("invalid-job")?;
    let expires = a[2].as_u64().ok_or("invalid-job")?;
    let relays: Vec<String> = serde_json::from_value(a[3].clone()).map_err(|_| "invalid-job")?;
    destinations(&relays, true).map_err(|_| "invalid-job")?;
    let state = a[4].as_str().ok_or("invalid-job")?;
    let signer = a[7].as_str().ok_or("invalid-job")?;
    let error: Option<String> = serde_json::from_value(a[8].clone()).map_err(|_| "invalid-job")?;
    let unsigned =
        draft(&serde_json::to_vec(&a[5]).map_err(|_| "invalid-job")?).map_err(|_| "invalid-job")?;
    if a[6] != unsigned.id {
        return Err("invalid-job");
    }
    let signed = signer == "signed";
    let event = if signed {
        let event = checked_event(&serde_json::to_vec(&a[10]).map_err(|_| "invalid-job")?)
            .map_err(|_| "invalid-job")?;
        if event.id != unsigned.id || originals(&event) != a[5] {
            return Err("invalid-job");
        }
        event
    } else {
        if !a[10].is_null() {
            return Err("invalid-job");
        }
        unsigned
    };
    let entries: Option<Vec<(String, Option<String>)>> =
        serde_json::from_value(a[9].clone()).map_err(|_| "invalid-job")?;
    let attempts = entries.map(|e| {
        e.into_iter()
            .map(|(outcome, message)| Attempt { outcome, message })
            .collect::<Vec<_>>()
    });
    let mut unstarted = false;
    if let Some(attempts) = &attempts {
        if !signed
            || state != "attempted"
            || attempts.len() != relays.len()
            || attempts[0].outcome == "unstarted"
        {
            return Err("invalid-job");
        }
        for attempt in attempts {
            if !matches!(
                attempt.outcome.as_str(),
                "accepted" | "rejected" | "unknown" | "unsent" | "unstarted"
            ) || (unstarted && attempt.outcome != "unstarted")
                || !attempt_message_valid(&attempt.outcome, attempt.message.as_deref())
            {
                return Err("invalid-job");
            }
            unstarted |= attempt.outcome == "unstarted";
        }
    }
    if expires <= due
        || !matches!(state, "scheduled" | "cancelled" | "consumed" | "attempted")
        || !matches!(signer, "unrequested" | "unknown" | "failed" | "signed")
        || ((state == "scheduled" || state == "cancelled") != (signer == "unrequested"))
        || (state == "attempted") != attempts.is_some()
        || (signer == "failed") != error.is_some()
        || error.as_deref().is_some_and(|e| {
            !matches!(
                e,
                "permission-denied"
                    | "signer-unavailable"
                    | "signer-timeout"
                    | "invalid-signer-response"
                    | "interrupted"
                    | "storage-failed"
            )
        })
    {
        return Err("invalid-job");
    }
    Ok(Job {
        due,
        expires,
        relays,
        state: state.into(),
        event,
        attempt: None,
        attempts,
        deferred: Some(Status {
            signer: signer.into(),
            error,
        }),
    })
}
pub(super) fn row(job: &Job, action: &str) -> Value {
    let mut row = json!({"type":"schedule","action":action,"mode":"sign-later","state":job.state,"id":job.event.id,"error":null});
    if action == "show" {
        let status = job.deferred.as_ref().expect("deferred row");
        let obj = row.as_object_mut().expect("object");
        for (k, v) in [
            ("due", json!(job.due)),
            ("expires", json!(job.expires)),
            ("relays", json!(job.relays)),
            ("draft", originals(&job.event)),
            (
                "event",
                if status.signer == "signed" {
                    json!(job.event)
                } else {
                    Value::Null
                },
            ),
            ("signer", json!(status.signer)),
            ("signer_error", json!(status.error)),
            ("attempts", job.attempt_rows().unwrap_or(json!([]))),
        ] {
            obj.insert(k.into(), v);
        }
    }
    row
}
pub(super) struct Pipes {
    #[cfg(test)]
    finish: Option<Box<dyn FnMut(Instant)>>,
    request: pipe::Sender,
    response: pipe::Receiver,
}
impl Pipes {
    fn stdio() -> Result<Self> {
        let request = std::io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| "invalid-policy")?;
        let response = std::io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| "invalid-policy")?;
        Ok(Self {
            #[cfg(test)]
            finish: None,
            request: pipe::Sender::from_owned_fd(request).map_err(|_| "invalid-policy")?,
            response: pipe::Receiver::from_owned_fd(response).map_err(|_| "invalid-policy")?,
        })
    }
    async fn exchange(
        &mut self,
        request: &[u8],
        grant: &Grant,
        expected: &Event,
        stop: crate::publish::Stop,
        partial: &mut bool,
    ) -> Result<Event> {
        let deadline = Instant::now() + Duration::from_millis(grant.timeout);
        let work = async {
            let mut written = 0;
            while written < request.len() {
                *partial = true;
                let n = self
                    .request
                    .write(&request[written..])
                    .await
                    .map_err(|_| "storage-failed")?;
                if n == 0 {
                    return Err("storage-failed");
                }
                written += n;
            }
            *partial = false;
            let mut bytes = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = self
                    .response
                    .read(&mut buf)
                    .await
                    .map_err(|_| "signer-unavailable")?;
                if n == 0 {
                    break;
                }
                if bytes.len() + n > WIRE_LIMIT {
                    return Err("invalid-signer-response");
                }
                bytes.extend_from_slice(&buf[..n]);
                let mut stream = serde_json::Deserializer::from_slice(&bytes).into_iter::<Value>();
                match stream.next() {
                    Some(Err(error)) if !error.is_eof() => return Err("invalid-signer-response"),
                    Some(Ok(_)) => {
                        let trailing = &bytes[stream.byte_offset()..];
                        if trailing.iter().any(|b| !b.is_ascii_whitespace()) {
                            return Err("invalid-signer-response");
                        }
                        if trailing.contains(&b'\n') {
                            // Invalid complete frames terminate immediately. A valid
                            // reply still cannot authorize dispatch before EOF.
                            if let Err("invalid-signer-response") =
                                parse_reply(&bytes, grant, expected)
                            {
                                return Err("invalid-signer-response");
                            }
                        }
                    }
                    _ => (),
                }
            }
            let result = parse_reply(&bytes, grant, expected);
            #[cfg(test)]
            if let Some(finish) = &mut self.finish {
                finish(deadline);
            }
            result
        };
        tokio::select! { biased;
            _ = tokio::time::sleep_until(deadline) => Err("signer-timeout"),
            _ = stop => Err("interrupted"),
            // Timer may have been pending before synchronous parsing/verification
            // crossed its deadline during this same poll.
            result = work => if Instant::now() >= deadline { Err("signer-timeout") } else { result },
        }
    }
}
fn check(
    opts: &Options,
    execution: &Execution,
    dir: &File,
    parent: &File,
    job: &Job,
    stop: &crate::publish::Stop,
) -> Result<()> {
    revalidate(opts, dir, parent, job)?;
    check_grant(opts, job)?;
    check_window(job, execution.now()?)?;
    if crate::publish::stopped(stop) {
        return Err("interrupted");
    }
    Ok(())
}
pub(super) async fn dispatch(
    opts: &Options,
    execution: &mut Execution,
    parent: File,
    dir: File,
    mut job: Job,
) -> Result<Value> {
    #[cfg(test)]
    let mut pipes = if let Some(pipes) = execution.signer_pipes.take() {
        pipes
    } else {
        Pipes::stdio()?
    };
    #[cfg(not(test))]
    let mut pipes = Pipes::stdio()?;
    let grant = opts.signer.as_ref().ok_or("invalid-arguments")?;
    let stop = crate::publish::stop_signal();
    #[cfg(test)]
    let stop = execution.stop.clone().unwrap_or(stop);
    check(opts, execution, &dir, &parent, &job, &stop)?;
    let mut request = serde_json::to_vec(&json!({"type":"sign-request","version":1,"correlation":grant.correlation,"mode":"sign-later","id":job.event.id,"pubkey":job.event.pubkey,"draft":originals(&job.event),"due":job.due,"expires":job.expires,"relays":job.relays})).map_err(|_| "storage-failed")?;
    request.push(b'\n');
    if request.len() > WIRE_LIMIT {
        return Err("too-large");
    }
    job.state = "consumed".into();
    job.deferred.as_mut().ok_or("storage-failed")?.signer = "unknown".into();
    commit_with(&opts.job, &dir, &job, |stage| {
        execution.checkpoint(Stage::SignClaimCommit(stage))
    })?;
    let claim_identity =
        fs::symlink_metadata(opts.job.join("state.json")).map_err(|_| "storage-failed")?;
    execution.checkpoint(Stage::SignClaimDurable)?;
    #[cfg(test)]
    let changed_opts = execution.post_claim_options.take().map(|change| {
        let mut changed = opts.clone();
        change(&mut changed);
        changed
    });
    #[cfg(test)]
    let opts = changed_opts.as_ref().unwrap_or(opts);
    check(opts, execution, &dir, &parent, &job, &stop)?;
    let current =
        fs::symlink_metadata(opts.job.join("state.json")).map_err(|_| "storage-failed")?;
    if (claim_identity.dev(), claim_identity.ino()) != (current.dev(), current.ino()) {
        return Err("storage-failed");
    }
    let mut partial = false;
    let result = pipes
        .exchange(&request, grant, &job.event, stop.clone(), &mut partial)
        .await;
    execution.partial_output = partial;
    match result {
        Ok(event) => {
            execution.checkpoint(Stage::SignResponse)?;
            check(opts, execution, &dir, &parent, &job, &stop)?;
            job.event = event;
            job.deferred.as_mut().ok_or("storage-failed")?.signer = "signed".into();
            commit_with(&opts.job, &dir, &job, |stage| {
                execution.checkpoint(Stage::SignSaveCommit(stage))
            })?;
            execution.checkpoint(Stage::SignSaved)?;
            check(opts, execution, &dir, &parent, &job, &stop)?;
            drop(pipes);
            execution.inherited_stop = Some(stop);
            dispatch_multi(opts, execution, parent, dir, job).await
        }
        Err(error) => {
            revalidate(opts, &dir, &parent, &job)?;
            let status = job.deferred.as_mut().ok_or("storage-failed")?;
            status.signer = "failed".into();
            status.error = Some(error.into());
            commit(&opts.job, &dir, &job)?;
            Err(error)
        }
    }
}

#[cfg(test)]
#[path = "deferred_tests.rs"]
mod tests;

fn parse_reply(bytes: &[u8], grant: &Grant, expected: &Event) -> Result<Event> {
    if bytes.is_empty() {
        return Err("signer-unavailable");
    }
    let mut stream = serde_json::Deserializer::from_slice(bytes).into_iter::<Value>();
    stream
        .next()
        .ok_or("invalid-signer-response")?
        .map_err(|_| "invalid-signer-response")?;
    if !bytes[stream.byte_offset()..].contains(&b'\n') {
        return Err("invalid-signer-response");
    }
    let value = strict(bytes)?;
    let obj = value.as_object().ok_or("invalid-signer-response")?;
    if value["type"] != "sign-response"
        || value["version"] != 1
        || value["correlation"] != grant.correlation
    {
        return Err("invalid-signer-response");
    }
    let status = value["status"].as_str().ok_or("invalid-signer-response")?;
    let keys: &[&str] = if status == "signed" {
        &["type", "version", "correlation", "status", "event"]
    } else {
        &["type", "version", "correlation", "status"]
    };
    if obj.len() != keys.len() || obj.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err("invalid-signer-response");
    }
    match status {
        "denied" => Err("permission-denied"),
        "unavailable" => Err("signer-unavailable"),
        "signed" => {
            let event = checked_event(
                &serde_json::to_vec(&value["event"]).map_err(|_| "invalid-signer-response")?,
            )
            .map_err(|_| "invalid-signer-response")?;
            if event.id != expected.id || originals(&event) != originals(expected) {
                return Err("invalid-signer-response");
            }
            Ok(event)
        }
        _ => Err("invalid-signer-response"),
    }
}
