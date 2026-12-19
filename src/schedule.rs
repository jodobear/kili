//! Offline intent only. Linux, trusted private parent, no dispatch authority.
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
// Linux O_NOFOLLOW | O_NONBLOCK. Check type before open too: FIFOs never wait.
const FILE_FLAGS: i32 = 0x20000 | 0x800;
const DIR_FLAGS: i32 = FILE_FLAGS | 0x10000;

struct Options {
    action: String,
    job: PathBuf,
    due: u64,
    expires: u64,
    relays: Vec<String>,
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
    if !matches!(action.as_str(), "create" | "show" | "cancel") {
        return Err("invalid-arguments");
    }
    let (mut job, mut due, mut expires) = (None, None, None);
    let mut urls = Vec::new();
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        let slot = match arg.as_str() {
            "--job" => Some(&mut job),
            "--due" if action == "create" => Some(&mut due),
            "--expires" if action == "create" => Some(&mut expires),
            _ => None,
        };
        if let Some(slot) = slot {
            if slot.is_some() {
                return Err("invalid-arguments");
            }
            *slot = Some(iter.next().ok_or("invalid-arguments")?.as_str());
        } else if arg.starts_with('-') || action != "create" {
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
    Ok(Options {
        action: action.clone(),
        job,
        due,
        expires,
        relays,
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
async fn input() -> Result<Event> {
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
    checked_event(&bytes)
}

// Array envelope avoids ambiguous duplicate JSON member names. Event remains a
// strict JSON string, reparsed by the same seven-field parser on every read.
struct Job {
    due: u64,
    expires: u64,
    relays: Vec<String>,
    state: String,
    event: Event,
}
impl Job {
    fn bytes(&self) -> Result<Vec<u8>> {
        let event = serde_json::to_string(&self.event).map_err(|_| "storage-failed")?;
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
        if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.len() > STORED_LIMIT {
            return Err("invalid-job");
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAGS)
            .open(state)
            .map_err(|_| "invalid-job")?;
        let mut bytes = Vec::new();
        file.take(STORED_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "invalid-job")?;
        if bytes.len() as u64 > STORED_LIMIT {
            return Err("invalid-job");
        }
        let (version, due, expires, relays, state, event): (
            u8,
            u64,
            u64,
            Vec<String>,
            String,
            String,
        ) = serde_json::from_slice(&bytes).map_err(|_| "invalid-job")?;
        if version != 1
            || expires <= due
            || !matches!(state.as_str(), "scheduled" | "cancelled")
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
        })
    }
    fn row(&self, action: &str) -> Value {
        if action == "show" {
            json!({"type":"schedule", "action":action, "state":self.state,"id":self.event.id,"due":self.due,"expires":self.expires,"relays":self.relays,"event":self.event,"error":null})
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
    let bytes = job.bytes()?;
    if bytes.len() as u64 > STORED_LIMIT {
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
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| "storage-failed")?;
        fs::rename(temp, path.join("state.json")).map_err(|_| "storage-failed")?;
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
async fn run(args: &[String]) -> Result<Value> {
    // Complete delivery through EOF even for rejected create policy/arguments.
    // Validate without reserving any storage; report argument/policy errors first.
    let opts = options(args);
    let event = if args.first().map(String::as_str) == Some("create") {
        Some(input().await)
    } else {
        None
    };
    let opts = opts?;
    let event = event.transpose()?;
    store(&opts, event)
}
pub async fn execute(args: Vec<String>) -> i32 {
    let action = args
        .first()
        .filter(|s| matches!(s.as_str(), "create" | "show" | "cancel"))
        .map(String::as_str)
        .unwrap_or("unknown");
    let result = tokio::select! {
        result = run(&args) => result,
        _ = tokio::signal::ctrl_c() => Err("storage-failed"),
    };
    let (row, code) = match result {
        Ok(row) => (row, 0),
        Err(error) => {
            crate::diagnostic(format_args!("applecider-cli: schedule {error}"));
            let code = if matches!(
                error,
                "invalid-arguments" | "invalid-policy" | "invalid-event" | "too-large"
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
    if crate::live::write(row).await.is_err() {
        return 1;
    }
    code
}

#[cfg(test)]
#[path = "schedule_tests.rs"]
mod tests;
