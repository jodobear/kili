//! Linux private schedule storage and explicit foreground execution.
use applecider::{Event, VerifiedEvent, relay::ClientMessage};
use serde_json::{Value, json};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use tokio::io::AsyncReadExt;

type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: usize = 65536;
const STORED_LIMIT: u64 = 524288;
const MULTI_LIMIT: u64 = 4 * 1024 * 1024;
// Linux O_NOFOLLOW | O_NONBLOCK. Check type before open too: FIFOs never wait.
const FILE_FLAGS: i32 = 0x20000 | 0x800;
const DIR_FLAGS: i32 = FILE_FLAGS | 0x10000;

#[derive(Clone)]
struct Options {
    action: String,
    job: PathBuf,
    due: u64,
    expires: u64,
    relays: Vec<String>,
    allow_id: Option<String>,
    timeout: u64,
    deferred: bool,
    signer: Option<deferred::Grant>,
}
fn decimal(s: &str) -> Result<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid-policy");
    }
    s.parse().map_err(|_| "invalid-policy")
}
fn destinations(urls: &[String], stored: bool) -> Result<Vec<String>> {
    if urls.is_empty() || urls.len() > 8 {
        return Err("invalid-policy");
    }
    let mut out = Vec::new();
    for url in urls {
        // Canonical stored default-port URLs need explicit-port expansion solely
        // for the shared input policy check. Stored strings must remain canonical.
        let expanded = match url.as_str() {
            "ws://127.0.0.1/" if stored => "ws://127.0.0.1:80/",
            "ws://[::1]/" if stored => "ws://[::1]:80/",
            _ => url,
        };
        let canonical = crate::args::relay_url(expanded).map_err(|_| "invalid-policy")?;
        if (stored && canonical != *url) || out.contains(&canonical) {
            return Err("invalid-policy");
        }
        out.push(canonical);
    }
    Ok(out)
}
fn options(args: &[String]) -> Result<Options> {
    let action = args.first().ok_or("invalid-arguments")?;
    if !matches!(action.as_str(), "create" | "show" | "cancel" | "run") {
        return Err("invalid-arguments");
    }
    let (mut job, mut due, mut expires) = (None, None, None);
    let (mut allow_id, mut timeout) = (None, None);
    let (mut mode, mut key, mut correlation, mut signer_timeout) = (None, None, None, None);
    let mut stdio = false;
    let mut urls = Vec::new();
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--signer-stdio" && action == "run" {
            if stdio {
                return Err("invalid-arguments");
            }
            stdio = true;
            continue;
        }
        let slot = match arg.as_str() {
            "--mode" if matches!(action.as_str(), "create" | "run") => Some(&mut mode),
            "--allow-pubkey" if action == "run" => Some(&mut key),
            "--correlation" if action == "run" => Some(&mut correlation),
            "--signer-timeout-ms" if action == "run" => Some(&mut signer_timeout),
            "--job" => Some(&mut job),
            "--due" if action == "create" => Some(&mut due),
            "--expires" if action == "create" => Some(&mut expires),
            "--allow-id" if action == "run" => Some(&mut allow_id),
            "--timeout-ms" if action == "run" => Some(&mut timeout),
            _ => None,
        };
        if let Some(slot) = slot {
            if slot.is_some() {
                return Err("invalid-arguments");
            }
            *slot = Some(iter.next().ok_or("invalid-arguments")?.as_str());
        } else if arg.starts_with('-') || !matches!(action.as_str(), "create" | "run") {
            return Err("invalid-arguments");
        } else {
            urls.push(arg.clone());
        }
    }
    let path = Path::new(job.filter(|s| !s.is_empty()).ok_or("invalid-arguments")?);
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("invalid-policy");
    }
    // Strip redundant separators and dot components without filesystem resolution.
    // A trailing '/.' or '/' lets Linux follow a final symlink before
    // symlink_metadata/O_NOFOLLOW. Parent checks and all job operations use
    // this one spelling.
    let job: PathBuf = path.components().collect();
    if job.file_name().is_none() {
        return Err("invalid-policy");
    }
    let (due, expires, relays) = if action == "create" {
        let due = decimal(due.ok_or("invalid-arguments")?)?;
        let expires = decimal(expires.ok_or("invalid-arguments")?)?;
        if expires <= due {
            return Err("invalid-policy");
        }
        (due, expires, destinations(&urls, false)?)
    } else {
        (0, 0, Vec::new())
    };
    let timeout = if action == "run" {
        if urls.is_empty() {
            return Err("invalid-arguments");
        }
        let n = decimal(timeout.ok_or("invalid-arguments")?)?;
        if n == 0 || n > 60000 {
            return Err("invalid-policy");
        }
        n
    } else {
        0
    };
    let relays = if action == "run" {
        destinations(&urls, false)?
    } else {
        relays
    };
    if action == "run" && allow_id.is_none() {
        return Err("invalid-arguments");
    }
    let deferred = match mode {
        None => false,
        Some("sign-later") => true,
        _ => return Err("invalid-arguments"),
    };
    let signer = if deferred && action == "run" {
        let key = key.ok_or("invalid-arguments")?;
        let correlation = correlation.ok_or("invalid-arguments")?;
        let timeout =
            decimal(signer_timeout.ok_or("invalid-arguments")?).map_err(|_| "invalid-arguments")?;
        if !stdio
            || !deferred::hex(key)
            || !deferred::hex(correlation)
            || !(1..=60000).contains(&timeout)
        {
            return Err("invalid-arguments");
        }
        Some(deferred::Grant {
            key: key.into(),
            correlation: correlation.into(),
            timeout,
        })
    } else {
        if key.is_some() || correlation.is_some() || signer_timeout.is_some() || stdio {
            return Err("invalid-arguments");
        }
        None
    };
    Ok(Options {
        action: action.clone(),
        job,
        due,
        expires,
        relays,
        allow_id: allow_id.map(str::to_owned),
        timeout,
        deferred,
        signer,
    })
}
fn checked_event(bytes: &[u8]) -> Result<Event> {
    let event = crate::event::parse(bytes).map_err(|_| "invalid-event")?;
    VerifiedEvent::try_from(event.clone()).map_err(|_| "invalid-event")?;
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
async fn input(unsigned: bool) -> Result<Event> {
    let mut stdin = tokio::io::stdin();
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    let mut oversized = false;
    loop {
        let n = stdin.read(&mut chunk).await.map_err(|_| "storage-failed")?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > LIMIT {
            oversized = true;
        }
        if !oversized {
            bytes.extend_from_slice(&chunk[..n]);
        }
    }
    if oversized {
        return Err("too-large");
    }
    if unsigned {
        deferred::draft(&bytes)
    } else {
        checked_event(&bytes)
    }
}

// Array envelope avoids ambiguous duplicate JSON member names. Event remains a
// strict JSON string, reparsed by the same seven-field parser on every read.
#[derive(Clone, PartialEq)]
struct Attempt {
    outcome: String,
    message: Option<String>,
}
fn attempt_message_valid(outcome: &str, message: Option<&str>) -> bool {
    matches!(outcome, "accepted" | "rejected") == message.is_some()
}
#[derive(Clone)]
struct Job {
    due: u64,
    expires: u64,
    relays: Vec<String>,
    state: String,
    event: Event,
    attempt: Option<Attempt>,
    attempts: Option<Vec<Attempt>>,
    deferred: Option<deferred::Status>,
}
impl Job {
    fn bytes(&self) -> Result<Vec<u8>> {
        if self.deferred.is_some() {
            return deferred::encode(self);
        }
        let event = serde_json::to_string(&self.event).map_err(|_| "storage-failed")?;
        if let Some(attempts) = &self.attempts {
            return serde_json::to_vec(&(
                3u8,
                self.due,
                self.expires,
                &self.relays,
                &self.state,
                event,
                attempts
                    .iter()
                    .map(|a| (&a.outcome, &a.message))
                    .collect::<Vec<_>>(),
            ))
            .map_err(|_| "storage-failed");
        }
        if let Some(attempt) = &self.attempt {
            return serde_json::to_vec(&(
                2u8,
                self.due,
                self.expires,
                &self.relays,
                &self.state,
                event,
                (&attempt.outcome, &attempt.message),
            ))
            .map_err(|_| "storage-failed");
        }
        serde_json::to_vec(&(
            1u8,
            self.due,
            self.expires,
            &self.relays,
            &self.state,
            event,
        ))
        .map_err(|_| "storage-failed")
    }
    fn read(path: &Path) -> Result<Self> {
        let state = path.join("state.json");
        let meta = fs::symlink_metadata(&state).map_err(|_| "invalid-job")?;
        if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.len() > MULTI_LIMIT {
            return Err("invalid-job");
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAGS)
            .open(state)
            .map_err(|_| "invalid-job")?;
        let mut bytes = Vec::new();
        file.take(MULTI_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "invalid-job")?;
        if bytes.len() as u64 > MULTI_LIMIT {
            return Err("invalid-job");
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid-job")?;
        let array = value.as_array().ok_or("invalid-job")?;
        if array.first() == Some(&json!(4)) {
            deferred::strict(&bytes).map_err(|_| "invalid-job")?;
            return deferred::decode(array);
        }
        let attempts = if array.len() == 7 && array[0] == 3 {
            let entries: Vec<(String, Option<String>)> =
                serde_json::from_value(array[6].clone()).map_err(|_| "invalid-job")?;
            let mut unstarted = false;
            let mut attempts = Vec::new();
            for (outcome, message) in entries {
                if !matches!(
                    outcome.as_str(),
                    "accepted" | "rejected" | "unknown" | "unsent" | "unstarted"
                ) || !attempt_message_valid(&outcome, message.as_deref())
                    || (unstarted && outcome != "unstarted")
                    || message.as_ref().is_some_and(|s| s.len() > LIMIT)
                {
                    return Err("invalid-job");
                }
                unstarted |= outcome == "unstarted";
                attempts.push(Attempt { outcome, message });
            }
            Some(attempts)
        } else {
            None
        };
        if bytes.len() as u64 > STORED_LIMIT && attempts.is_none() {
            return Err("invalid-job");
        }
        let attempt = if array.len() == 7 && array[0] == 2 {
            let (outcome, message): (String, Option<String>) =
                serde_json::from_value(array[6].clone()).map_err(|_| "invalid-job")?;
            if !matches!(
                outcome.as_str(),
                "accepted" | "rejected" | "unknown" | "unsent"
            ) || !attempt_message_valid(&outcome, message.as_deref())
            {
                return Err("invalid-job");
            }
            Some(Attempt { outcome, message })
        } else {
            None
        };
        let envelope = if attempt.is_some() || attempts.is_some() {
            Value::Array(array[..6].to_vec())
        } else {
            value
        };
        let (version, due, expires, relays, state, event): (
            u8,
            u64,
            u64,
            Vec<String>,
            String,
            String,
        ) = serde_json::from_value(envelope).map_err(|_| "invalid-job")?;
        if (if let Some(attempts) = &attempts {
            version != 3
                || state != "attempted"
                || !(2..=8).contains(&relays.len())
                || attempts.len() != relays.len()
                || attempts.first().is_none_or(|a| a.outcome == "unstarted")
        } else if attempt.is_some() {
            version != 2 || state != "attempted" || relays.len() != 1
        } else {
            version != 1 || !matches!(state.as_str(), "scheduled" | "cancelled")
        }) || expires <= due
            || event.len() > LIMIT
        {
            return Err("invalid-job");
        }
        destinations(&relays, true).map_err(|_| "invalid-job")?;
        let event = checked_event(event.as_bytes()).map_err(|_| "invalid-job")?;
        Ok(Self {
            due,
            expires,
            relays,
            state,
            event,
            attempt,
            attempts,
            deferred: None,
        })
    }
    fn attempt_rows(&self) -> Option<Value> {
        self.attempts.as_ref().map(|attempts| {
            Value::Array(self.relays.iter().zip(attempts).map(|(relay, a)|
            json!({"relay":relay, "outcome":a.outcome, "message":a.message})).collect())
        })
    }
    fn row(&self, action: &str) -> Value {
        if self.deferred.is_some() {
            return deferred::row(self, action);
        }
        if action == "show" {
            let mut row = json!({"type":"schedule", "action":action, "state":self.state,"id":self.event.id,"due":self.due,"expires":self.expires,"relays":self.relays,"event":self.event,"error":null});
            if let Some(attempt) = &self.attempt {
                row["attempt"] = json!({"relay":self.relays[0], "outcome":attempt.outcome, "message":attempt.message});
            }
            if let Some(attempts) = self.attempt_rows() {
                row["attempts"] = attempts;
            }
            row
        } else {
            json!({"type":"schedule","action":action,"state":self.state,"id":self.event.id,"error":null})
        }
    }
}
fn private_dir(path: &Path) -> Result<File> {
    let meta = fs::symlink_metadata(path).map_err(|_| "storage-failed")?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 {
        return Err("invalid-policy");
    }
    OpenOptions::new()
        .read(true)
        .custom_flags(DIR_FLAGS)
        .open(path)
        .map_err(|_| "storage-failed")
}
fn commit(path: &Path, dir: &File, job: &Job) -> Result<()> {
    commit_with(path, dir, job, |_| Ok(()))
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum CommitStage {
    Write,
    FileSync,
    Rename,
    DirectorySync,
}
fn commit_with(
    path: &Path,
    dir: &File,
    job: &Job,
    mut checkpoint: impl FnMut(CommitStage) -> Result<()>,
) -> Result<()> {
    let bytes = job.bytes()?;
    if bytes.len() as u64
        > if job.attempts.is_some() {
            MULTI_LIMIT
        } else {
            STORED_LIMIT
        }
    {
        return Err("storage-failed");
    }
    // Never reuse or truncate an abandoned temporary file. Bounded reservation
    // attempts fail closed if all names remain occupied after interrupted writes.
    for index in 0..16 {
        let temp = path.join(format!("next-{}-{index}", std::process::id()));
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(FILE_FLAGS)
            .open(&temp)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("storage-failed"),
        };
        checkpoint(CommitStage::Write)?;
        file.write_all(&bytes).map_err(|_| "storage-failed")?;
        checkpoint(CommitStage::FileSync)?;
        file.sync_all().map_err(|_| "storage-failed")?;
        checkpoint(CommitStage::Rename)?;
        fs::rename(temp, path.join("state.json")).map_err(|_| "storage-failed")?;
        checkpoint(CommitStage::DirectorySync)?;
        dir.sync_all().map_err(|_| "storage-failed")?;
        return Ok(());
    }
    Err("storage-failed")
}
fn store(opts: &Options, event: Option<Event>) -> Result<Value> {
    let parent_path = opts
        .job
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = private_dir(parent_path)?;
    if let Some(event) = event {
        DirBuilder::new()
            .mode(0o700)
            .create(&opts.job)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    "job-exists"
                } else {
                    "storage-failed"
                }
            })?;
        let dir = private_dir(&opts.job)?;
        dir.try_lock().map_err(|_| "storage-failed")?;
        let job = Job {
            due: opts.due,
            expires: opts.expires,
            relays: opts.relays.clone(),
            state: "scheduled".into(),
            event,
            attempt: None,
            attempts: None,
            deferred: opts.deferred.then(deferred::Status::default),
        };
        commit(&opts.job, &dir, &job)?;
        parent.sync_all().map_err(|_| "storage-failed")?;
        Ok(job.row(&opts.action))
    } else {
        match fs::symlink_metadata(&opts.job) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("job-missing"),
            Err(_) => return Err("storage-failed"),
            Ok(_) => (),
        }
        let dir = private_dir(&opts.job).map_err(|_| "invalid-job")?;
        // Directory itself owns the stable lock inode, including after rename.
        // Never block on a contender or remove/recreate any lock path.
        dir.try_lock().map_err(|_| "storage-failed")?;
        let mut job = Job::read(&opts.job)?;
        if opts.action == "cancel" {
            if job.deferred.is_some() && job.state != "scheduled" && job.state != "cancelled" {
                return Err("already-consumed");
            }
            if job.attempt.is_some() || job.attempts.is_some() {
                return Err("already-attempted");
            }
            if job.state != "cancelled" {
                job.state = "cancelled".into();
                commit(&opts.job, &dir, &job)?;
            }
            // Also retry sync after a prior uncertain post-rename failure.
            dir.sync_all()
                .and_then(|()| parent.sync_all())
                .map_err(|_| "storage-failed")?;
        }
        Ok(job.row(&opts.action))
    }
}
fn parent_path(opts: &Options) -> &Path {
    opts.job
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
fn eligible(opts: &Options, job: &Job, now: u64) -> Result<()> {
    if job.deferred.is_some() {
        if !opts.deferred {
            return Err("invalid-arguments");
        }
        if job.state != "scheduled" && job.state != "cancelled" {
            return Err("already-consumed");
        }
        check_grant(opts, job)?;
    } else if opts.deferred {
        return Err("invalid-arguments");
    }
    if job.attempt.is_some() || job.attempts.is_some() {
        return Err("already-attempted");
    }
    if job.state == "cancelled" {
        return Err("cancelled");
    }
    if opts.relays.len() != job.relays.len() {
        return Err("invalid-policy");
    }
    if opts.allow_id.as_deref() != Some(job.event.id.as_str()) || opts.relays != job.relays {
        return Err("permission-denied");
    }
    if now < job.due {
        return Err("not-due");
    }
    if now >= job.expires {
        return Err("expired");
    }
    Ok(())
}
fn now() -> Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| "storage-failed")
}
fn revalidate(opts: &Options, dir: &File, parent: &File, expected: &Job) -> Result<()> {
    for (path, held) in [(&opts.job as &Path, dir), (parent_path(opts), parent)] {
        let current = private_dir(path)?;
        let a = current.metadata().map_err(|_| "storage-failed")?;
        let b = held.metadata().map_err(|_| "storage-failed")?;
        if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
            return Err("storage-failed");
        }
    }
    if Job::read(&opts.job)?.bytes()? != expected.bytes()? {
        return Err("invalid-job");
    }
    Ok(())
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage {
    BeforeLock,
    SignClaimCommit(CommitStage),
    SignClaimDurable,
    SignResponse,
    SignSaveCommit(CommitStage),
    SignSaved,
    Selected,
    Durable,
    Observed(&'static str),
    PeerSelected(usize),
    PeerDurable(usize),
    PeerObserved(usize, &'static str),
    PeerSaved(usize),
    PeerCommit(usize, bool, CommitStage),
    PeerCleanup(usize),
}
#[cfg(test)]
type PublicationProvider = Box<dyn FnMut(usize, &mut crate::publish::Publication)>;
#[cfg(test)]
type OptionsRevision = Box<dyn FnOnce(&mut Options)>;
#[derive(Default)]
struct Execution {
    #[cfg(test)]
    cleanup_failure_at: Option<usize>,
    #[cfg(test)]
    cleanup_failed_join: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    #[cfg(test)]
    post_claim_options: Option<OptionsRevision>,
    partial_output: bool,
    #[cfg(test)]
    signer_pipes: Option<deferred::Pipes>,
    inherited_stop: Option<crate::publish::Stop>,
    #[cfg(test)]
    publication: Option<PublicationProvider>,
    #[cfg(test)]
    stop: Option<crate::publish::Stop>,
    #[cfg(test)]
    clock: Option<Box<dyn Fn() -> Result<u64>>>,
    #[cfg(test)]
    checkpoint: Option<Box<dyn FnMut(Stage) -> Result<()>>>,
}
impl Execution {
    fn now(&self) -> Result<u64> {
        #[cfg(test)]
        if let Some(clock) = &self.clock {
            return clock();
        }
        now()
    }
    fn checkpoint(&mut self, stage: Stage) -> Result<()> {
        #[cfg(test)]
        if let Some(checkpoint) = &mut self.checkpoint {
            return checkpoint(stage);
        }
        let _ = stage;
        Ok(())
    }
}
#[cfg(test)]
async fn dispatch(opts: &Options) -> Result<Value> {
    dispatch_with(opts, &mut Execution::default()).await
}
async fn dispatch_with(opts: &Options, execution: &mut Execution) -> Result<Value> {
    let parent = private_dir(parent_path(opts))?;
    if !opts.job.try_exists().map_err(|_| "storage-failed")? {
        return Err("job-missing");
    }
    execution.checkpoint(Stage::BeforeLock)?;
    let dir = private_dir(&opts.job).map_err(|e| if opts.deferred { e } else { "invalid-job" })?;
    dir.try_lock().map_err(|_| "storage-failed")?;
    let mut job = Job::read(&opts.job)?;
    eligible(opts, &job, execution.now()?)?;
    if job.deferred.is_some() {
        return deferred::dispatch(opts, execution, parent, dir, job).await;
    }
    if job.relays.len() > 1 {
        return dispatch_multi(opts, execution, parent, dir, job).await;
    }
    execution.checkpoint(Stage::Selected)?;
    let mut contact_error = None;
    let result =
        crate::publish::attempt(&job.relays.clone(), opts.timeout, job.event.clone(), || {
            let prepared = (|| -> Result<()> {
                revalidate(opts, &dir, &parent, &job)?;
                eligible(opts, &job, execution.now()?)?;
                job.state = "attempted".into();
                job.attempt = Some(Attempt {
                    outcome: "unknown".into(),
                    message: None,
                });
                commit(&opts.job, &dir, &job)?;
                execution.checkpoint(Stage::Durable)?;
                // Sync can cross expiry or revocation. Recheck after persistence,
                // before the publication owner starts its network driver.
                revalidate(opts, &dir, &parent, &job)?;
                let now = execution.now()?;
                if now >= job.expires {
                    return Err("expired");
                }
                if now < job.due {
                    return Err("not-due");
                }
                Ok(())
            })();
            prepared.map_err(|error| {
                contact_error = Some(error);
                error.into()
            })
        })
        .await
        .map_err(|_| contact_error.unwrap_or("storage-failed"))?;
    let (outcome, message) = result.reports.into_iter().next().ok_or("storage-failed")?;
    execution.checkpoint(Stage::Observed(outcome))?;
    job.attempt = Some(Attempt {
        outcome: outcome.into(),
        message: message.clone(),
    });
    commit(&opts.job, &dir, &job)?;
    if !result.shutdown_ok {
        return Err("storage-failed");
    }
    Ok(
        json!({"type":"schedule", "action":"run", "state":"attempted", "id":job.event.id, "relay":job.relays[0], "outcome":outcome, "message":message, "error":null}),
    )
}
fn check_window(job: &Job, time: u64) -> Result<()> {
    if time < job.due {
        return Err("not-due");
    }
    if time >= job.expires {
        return Err("expired");
    }
    Ok(())
}
fn check_grant(opts: &Options, job: &Job) -> Result<()> {
    if job.deferred.is_some()
        && opts
            .signer
            .as_ref()
            .is_none_or(|grant| grant.key != job.event.pubkey)
    {
        return Err("permission-denied");
    }
    if opts.allow_id.as_deref() != Some(job.event.id.as_str()) || opts.relays != job.relays {
        return Err("permission-denied");
    }
    Ok(())
}
async fn dispatch_multi(
    opts: &Options,
    execution: &mut Execution,
    parent: File,
    dir: File,
    mut job: Job,
) -> Result<Value> {
    // This signal future remains owned and latched through every peer and commit.
    let stop = execution
        .inherited_stop
        .clone()
        .unwrap_or_else(crate::publish::stop_signal);
    #[cfg(test)]
    let stop = execution.stop.clone().unwrap_or(stop);
    let check_stop = || {
        if crate::publish::stopped(&stop) {
            Err("interrupted")
        } else {
            Ok(())
        }
    };
    check_stop()?;
    for index in 0..job.relays.len() {
        execution.checkpoint(Stage::PeerSelected(index))?;
        revalidate(opts, &dir, &parent, &job)?;
        check_grant(opts, &job)?;
        check_window(&job, execution.now()?)?;
        check_stop()?;
        if job.attempts.is_none() {
            job.state = "attempted".into();
            job.attempts = Some(
                job.relays
                    .iter()
                    .map(|_| Attempt {
                        outcome: "unstarted".into(),
                        message: None,
                    })
                    .collect(),
            );
        }
        job.attempts.as_mut().ok_or("storage-failed")?[index].outcome = "unknown".into();
        commit_with(&opts.job, &dir, &job, |stage| {
            execution.checkpoint(Stage::PeerCommit(index, false, stage))
        })?;
        execution.checkpoint(Stage::PeerDurable(index))?;
        let mut contact_error = None;
        #[cfg(not(test))]
        let cleanup = crate::publish::Cleanup::default();
        #[cfg(test)]
        let cleanup = crate::publish::Cleanup {
            abort_network: execution.cleanup_failure_at == Some(index),
            failed_join: execution.cleanup_failed_join.clone(),
        };
        let result = crate::publish::attempt_with_cleanup(
            &job.relays[index..=index],
            opts.timeout,
            job.event.clone(),
            || {
                let result = (|| {
                    revalidate(opts, &dir, &parent, &job)?;
                    check_grant(opts, &job)?;
                    check_window(&job, execution.now()?)?;
                    check_stop()
                })();
                result.map_err(|error| {
                    contact_error = Some(error);
                    error.into()
                })
            },
            stop.clone(),
            cleanup,
        )
        .await
        .map_err(|_| {
            contact_error.unwrap_or(if crate::publish::stopped(&stop) {
                "interrupted"
            } else {
                "storage-failed"
            })
        })?;
        #[cfg(test)]
        let result = {
            let mut result = result;
            if let Some(publication) = &mut execution.publication {
                publication(index, &mut result);
            }
            result
        };
        let (outcome, message) = result.reports.into_iter().next().ok_or("storage-failed")?;
        execution.checkpoint(Stage::PeerObserved(index, outcome))?;
        // Never overwrite a changed or untrusted snapshot, even with an observed ACK.
        revalidate(opts, &dir, &parent, &job)?;
        check_grant(opts, &job)?;
        job.attempts.as_mut().ok_or("storage-failed")?[index] = Attempt {
            outcome: outcome.into(),
            message,
        };
        commit_with(&opts.job, &dir, &job, |stage| {
            execution.checkpoint(Stage::PeerCommit(index, true, stage))
        })?;
        execution.checkpoint(Stage::PeerSaved(index))?;
        execution.checkpoint(Stage::PeerCleanup(index))?;
        if !result.shutdown_ok {
            return Err("storage-failed");
        }
        // Successful save can cross revocation, including at the final peer.
        revalidate(opts, &dir, &parent, &job)?;
        if result.interrupted {
            return Err("interrupted");
        }
        check_stop()?;
        check_window(&job, execution.now()?)?;
    }
    let mut row = json!({"type":"schedule", "action":"run", "state":"attempted", "id":job.event.id, "attempts":job.attempt_rows(), "error":null});
    if job.deferred.is_some() {
        row["mode"] = json!("sign-later");
    }
    Ok(row)
}
async fn run(args: &[String], output_allowed: &std::cell::Cell<bool>) -> Result<Value> {
    // Complete delivery through EOF even for rejected create policy/arguments.
    // Validate without reserving any storage; report argument/policy errors first.
    let opts = options(args);
    let event = if args.first().map(String::as_str) == Some("create") {
        Some(input(opts.as_ref().is_ok_and(|o| o.deferred)).await)
    } else {
        None
    };
    let opts = opts?;
    let event = event.transpose()?;
    if opts.action == "run" {
        let mut execution = Execution::default();
        let result = dispatch_with(&opts, &mut execution).await;
        output_allowed.set(!execution.partial_output);
        result
    } else {
        store(&opts, event)
    }
}
pub async fn execute(args: Vec<String>) -> i32 {
    let action = args
        .first()
        .filter(|s| matches!(s.as_str(), "create" | "show" | "cancel" | "run"))
        .map(String::as_str)
        .unwrap_or("unknown");
    let output_allowed = std::cell::Cell::new(true);
    let result = if action == "run" {
        run(&args, &output_allowed).await
    } else {
        tokio::select! {
            result = run(&args, &output_allowed) => result,
            _ = tokio::signal::ctrl_c() => Err("storage-failed"),
        }
    };
    let (row, code) = match result {
        Ok(row) => {
            let code = if action == "run"
                && if let Some(attempts) = row["attempts"].as_array() {
                    attempts.iter().any(|a| a["outcome"] != "accepted")
                } else {
                    row["outcome"] != "accepted"
                } {
                1
            } else {
                0
            };
            (row, code)
        }
        Err(error) => {
            crate::diagnostic(format_args!("applecider-cli: schedule {error}"));
            let code = if matches!(
                error,
                "invalid-arguments"
                    | "invalid-policy"
                    | "invalid-event"
                    | "too-large"
                    | "permission-denied"
                    | "invalid-signer-response"
            ) {
                2
            } else {
                1
            };
            (
                json!({"type":"schedule", "action":action,"error":error}),
                code,
            )
        }
    };
    if !output_allowed.get() {
        return 1;
    }
    if crate::live::write(row).await.is_err() {
        return 1;
    }
    code
}

#[cfg(test)]
#[path = "schedule_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "schedule_multi_tests.rs"]
mod multi_tests;

#[path = "deferred.rs"]
mod deferred;
