#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink},
        net::UnixListener,
    },
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "schedule-storage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        Self(p)
    }
    fn job(&self) -> PathBuf {
        self.0.join("job")
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn fixture() -> Value {
    serde_json::from_str::<Value>(include_str!("../dev/publish.pinned.json")).unwrap()["fixtures"]
        [0]
    .clone()
}
async fn call(action: &str, job: &Path, expected: i32) -> Value {
    timeout(Duration::from_secs(5), async {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kili"));
        cmd.args(["schedule", action, "--job"])
            .arg(job)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if action == "create" {
            cmd.args(["--due", "60", "--expires", "61", "ws://127.0.0.1:80/"]);
        }
        let mut child = cmd.spawn().unwrap();
        if action == "create" {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(fixture().to_string().as_bytes())
                .await
                .unwrap();
        } else {
            drop(child.stdin.take());
        }
        let output = child.wait_with_output().await.unwrap();
        assert_eq!(output.status.code(), Some(expected), "{:?}", output);
        assert_eq!(output.stdout.iter().filter(|b| **b == b'\n').count(), 1);
        serde_json::from_slice(&output.stdout).unwrap()
    })
    .await
    .expect("storage command must not block")
}
async fn bad(job: &Path) {
    for action in ["show", "cancel"] {
        assert_eq!(
            call(action, job, 1).await,
            json!({"type":"schedule","action":action,"error":"invalid-job"})
        );
    }
}
#[tokio::test]
async fn interrupted_creation_remains_invalid_and_cannot_be_reused() {
    let scratch = Scratch::new();
    let job = scratch.job();
    fs::DirBuilder::new().mode(0o700).create(&job).unwrap();
    for staged in [None, Some(b"incomplete".as_slice())] {
        if let Some(bytes) = staged {
            fs::write(job.join("next-abandoned"), bytes).unwrap();
        }
        bad(&job).await;
        assert!(!job.join("state.json").exists());
        assert_eq!(call("create", &job, 1).await["error"], "job-exists");
    }
}
// A concurrent fork may keep this open file description alive after drop.
fn release_lock(lock: File) -> File {
    let retained = lock.try_clone().unwrap();
    lock.unlock().unwrap();
    retained
}
#[tokio::test]
async fn directory_lock_covers_read_modify_write_and_keeps_inode() {
    let scratch = Scratch::new();
    let job = scratch.job();
    call("create", &job, 0).await;
    let meta = fs::metadata(&job).unwrap();
    let lock = File::open(&job).unwrap();
    lock.try_lock().unwrap();
    let original = fs::read(job.join("state.json")).unwrap();
    for action in ["show", "cancel"] {
        assert_eq!(call(action, &job, 1).await["error"], "storage-failed");
    }
    assert_eq!(fs::read(job.join("state.json")).unwrap(), original);
    let _retained = release_lock(lock);
    call("cancel", &job, 0).await;
    let after = fs::metadata(&job).unwrap();
    assert_eq!((meta.dev(), meta.ino()), (after.dev(), after.ino()));
    let lock = File::open(&job).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(call("cancel", &job, 1).await["error"], "storage-failed");
    let _retained = release_lock(lock);
    assert_eq!(call("show", &job, 0).await["state"], "cancelled");
}
#[tokio::test]
async fn interrupted_cancel_preserves_old_commit_then_recovers_new_commit() {
    let scratch = Scratch::new();
    let job = scratch.job();
    call("create", &job, 0).await;
    let original = fs::read(job.join("state.json")).unwrap();
    let mut next: Value = serde_json::from_slice(&original).unwrap();
    next[4] = json!("cancelled");
    let temp = job.join("next-abandoned");
    fs::write(&temp, next.to_string()).unwrap();
    fs::set_permissions(&temp, fs::Permissions::from_mode(0o600)).unwrap();
    File::open(&temp).unwrap().sync_all().unwrap();
    assert_eq!(call("show", &job, 0).await["state"], "scheduled");
    assert_eq!(fs::read(job.join("state.json")).unwrap(), original);
    fs::rename(&temp, job.join("state.json")).unwrap();
    File::open(&job).unwrap().sync_all().unwrap();
    assert_eq!(call("show", &job, 0).await["state"], "cancelled");
    call("cancel", &job, 0).await;
    assert_eq!(call("show", &job, 0).await["event"], fixture());
}
#[tokio::test]
async fn corrupt_state_never_defaults_to_scheduled_or_cancels() {
    let scratch = Scratch::new();
    let job = scratch.job();
    call("create", &job, 0).await;
    let original = fs::read(job.join("state.json")).unwrap();
    let valid: Value = serde_json::from_slice(&original).unwrap();
    let mut cases = vec![b"{".to_vec(), b"{}".to_vec(), vec![b'x'; 524289]];
    for (index, value) in [
        (0, json!(2)),
        (1, json!(61)),
        (3, json!(["ws://127.0.0.1/?secret"])),
        (3, json!(["wss://first.example.org/"])),
        (3, json!(["ws://127.0.0.1/", "ws://127.0.0.1/"])),
        (4, json!(null)),
        (4, json!("pending")),
        (5, json!("{}")),
    ] {
        let mut changed = valid.clone();
        changed[index] = value;
        cases.push(changed.to_string().into_bytes());
    }
    let mut duplicate = fixture().to_string();
    duplicate.insert_str(1, "\"content\":\"forged\",");
    let mut changed = valid.clone();
    changed[5] = json!(duplicate);
    cases.push(changed.to_string().into_bytes());
    let mut forged = fixture();
    forged["content"] = json!("forged");
    let mut changed = valid.clone();
    changed[5] = json!(forged.to_string());
    cases.push(changed.to_string().into_bytes());
    for bytes in cases {
        fs::write(job.join("state.json"), &bytes).unwrap();
        bad(&job).await;
        assert_eq!(fs::read(job.join("state.json")).unwrap(), bytes);
    }
    fs::write(job.join("state.json"), original).unwrap();
    assert_eq!(call("show", &job, 0).await["state"], "scheduled");
    assert_eq!(fs::metadata(&job).unwrap().mode() & 0o777, 0o700);
    assert_eq!(
        fs::metadata(job.join("state.json")).unwrap().mode() & 0o777,
        0o600
    );
}
#[tokio::test]
async fn nonregular_state_and_job_paths_fail_without_blocking() {
    use std::os::{fd::AsRawFd, unix::fs::FileTypeExt};

    let scratch = Scratch::new();
    // Exercise private workspace roots longer than a Unix socket address.
    let job = scratch.0.join("j".repeat(120));
    call("create", &job, 0).await;
    let state = job.join("state.json");
    let backup = scratch.0.join("backup");
    fs::rename(&state, &backup).unwrap();
    symlink(&backup, &state).unwrap();
    bad(&job).await;
    fs::remove_file(&state).unwrap();
    fs::create_dir(&state).unwrap();
    bad(&job).await;
    fs::remove_dir(&state).unwrap();
    // Bind through the directory descriptor. The CLI still receives the full path.
    let directory = File::open(&job).unwrap();
    let socket = format!("/proc/self/fd/{}/state.json", directory.as_raw_fd());
    let listener = UnixListener::bind(socket).unwrap();
    assert!(
        fs::symlink_metadata(&state)
            .unwrap()
            .file_type()
            .is_socket()
    );
    bad(&job).await;
    drop(listener);
    fs::remove_file(&state).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&state)
            .status()
            .unwrap()
            .success()
    );
    bad(&job).await;
    fs::remove_file(&state).unwrap();
    fs::rename(&backup, &state).unwrap();
    call("cancel", &job, 0).await;
    let alias = scratch.0.join("alias");
    symlink(&job, &alias).unwrap();
    bad(&alias).await;
}

fn spelling(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", path.display()))
}
const PATH_SUFFIXES: [&str; 7] = ["", "/", "/.", "//", "/./", "/./.", "//.//"];

async fn reject_job_alias(action: &str) {
    let scratch = Scratch::new();
    let job = scratch.job();
    call("create", &job, 0).await;
    let original = fs::read(job.join("state.json")).unwrap();
    let alias = scratch.0.join("alias");
    symlink(&job, &alias).unwrap();
    for suffix in PATH_SUFFIXES {
        assert_eq!(
            call(action, &spelling(&alias, suffix), 1).await,
            json!({"type":"schedule","action":action,"error":"invalid-job"}),
            "alias suffix {suffix:?}"
        );
        assert_eq!(fs::read(job.join("state.json")).unwrap(), original);
        assert_eq!(fs::read_link(&alias).unwrap(), job);
        let shown = call("show", &job, 0).await;
        assert_eq!(shown["state"], "scheduled");
        assert_eq!(shown["event"], fixture());
    }
}
#[tokio::test]
async fn show_rejects_job_symlink_with_separator_or_dot_suffix() {
    reject_job_alias("show").await;
}
#[tokio::test]
async fn cancel_rejects_job_symlink_with_separator_or_dot_suffix() {
    reject_job_alias("cancel").await;
}
#[tokio::test]
async fn create_never_replaces_job_alias_with_separator_or_dot_suffix() {
    let scratch = Scratch::new();
    let job = scratch.job();
    call("create", &job, 0).await;
    let original = fs::read(job.join("state.json")).unwrap();
    for target in [&job, &scratch.0.join("absent")] {
        let alias = scratch.0.join("alias");
        symlink(target, &alias).unwrap();
        for suffix in PATH_SUFFIXES {
            assert_eq!(
                call("create", &spelling(&alias, suffix), 1).await["error"],
                "job-exists"
            );
            assert_eq!(fs::read_link(&alias).unwrap(), *target);
            assert_eq!(fs::read(job.join("state.json")).unwrap(), original);
            assert!(!scratch.0.join("absent").exists());
        }
        fs::remove_file(alias).unwrap();
    }
}
#[tokio::test]
async fn direct_job_separator_and_dot_spellings_preserve_all_operations() {
    for path in [".", "./", "./.", "/", "//", "/./", "..", "../job"] {
        for action in ["create", "show", "cancel"] {
            assert_eq!(
                call(action, Path::new(path), 2).await["error"],
                "invalid-policy"
            );
        }
    }
    for suffix in PATH_SUFFIXES {
        let scratch = Scratch::new();
        let job = scratch.job();
        // First create the direct directory, preserving existing accepted syntax.
        call("create", &job, 0).await;
        let spelled = spelling(&job, suffix);
        let shown = call("show", &spelled, 0).await;
        assert_eq!(shown["state"], "scheduled");
        assert_eq!(shown["event"], fixture());
        assert_eq!(call("create", &spelled, 1).await["error"], "job-exists");
        assert_eq!(call("cancel", &spelled, 0).await["state"], "cancelled");
        assert_eq!(call("show", &job, 0).await["state"], "cancelled");
    }
}
#[tokio::test]
async fn parent_symlink_syntax_cannot_bypass_private_direct_parent_policy() {
    let scratch = Scratch::new();
    let parent = scratch.0.join("parent");
    fs::DirBuilder::new().mode(0o700).create(&parent).unwrap();
    let alias = scratch.0.join("alias");
    symlink(&parent, &alias).unwrap();
    for suffix in PATH_SUFFIXES {
        let candidate = PathBuf::from(format!("{}{suffix}/job", alias.display()));
        for action in ["create", "show", "cancel"] {
            assert_eq!(call(action, &candidate, 2).await["error"], "invalid-policy");
            assert!(!parent.join("job").exists());
        }
    }
    // Trusted direct-parent syntax remains usable, with permissions enforced.
    for suffix in PATH_SUFFIXES {
        let candidate = PathBuf::from(format!("{}{suffix}/job", parent.display()));
        assert_eq!(call("create", &candidate, 0).await["state"], "scheduled");
        assert_eq!(call("show", &candidate, 0).await["event"], fixture());
        assert_eq!(call("cancel", &candidate, 0).await["state"], "cancelled");
        fs::remove_dir_all(parent.join("job")).unwrap();
    }
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    for suffix in PATH_SUFFIXES {
        let candidate = PathBuf::from(format!("{}{suffix}/job", parent.display()));
        assert_eq!(
            call("create", &candidate, 2).await["error"],
            "invalid-policy"
        );
        assert!(!parent.join("job").exists());
    }
}
