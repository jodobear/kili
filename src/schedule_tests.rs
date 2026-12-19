use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "schedule-commit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn job() -> Job {
    let fixture: Value = serde_json::from_str(include_str!("../dev/publish.pinned.json")).unwrap();
    Job {
        due: 60,
        expires: 61,
        relays: vec!["ws://127.0.0.1/".into()],
        state: "cancelled".into(),
        event: checked_event(fixture["fixtures"][0].to_string().as_bytes()).unwrap(),
    }
}
#[test]
fn occupied_temps_never_overwritten_or_followed() {
    for symlinks in [false, true] {
        let scratch = Scratch::new();
        let dir = private_dir(&scratch.0).unwrap();
        let state = scratch.0.join("state.json");
        fs::write(&state, b"prior commit").unwrap();
        let sentinel = scratch.0.join("sentinel");
        fs::write(&sentinel, b"keep").unwrap();
        for index in 0..16 {
            let path = scratch
                .0
                .join(format!("next-{}-{index}", std::process::id()));
            if symlinks {
                std::os::unix::fs::symlink(&sentinel, &path).unwrap();
            } else {
                fs::write(path, b"keep").unwrap();
            }
        }
        assert_eq!(commit(&scratch.0, &dir, &job()), Err("storage-failed"));
        assert_eq!(fs::read(state).unwrap(), b"prior commit");
        assert_eq!(fs::read(sentinel).unwrap(), b"keep");
        for index in 0..16 {
            assert_eq!(
                fs::read(
                    scratch
                        .0
                        .join(format!("next-{}-{index}", std::process::id()))
                )
                .unwrap(),
                b"keep"
            );
        }
    }
}
#[test]
fn failed_rename_preserves_prior_path_and_abandoned_temp() {
    let scratch = Scratch::new();
    let dir = private_dir(&scratch.0).unwrap();
    let state = scratch.0.join("state.json");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("sentinel"), b"keep").unwrap();
    assert_eq!(commit(&scratch.0, &dir, &job()), Err("storage-failed"));
    assert_eq!(fs::read(state.join("sentinel")).unwrap(), b"keep");
    let temp = scratch.0.join(format!("next-{}-0", std::process::id()));
    assert_eq!(fs::read(temp).unwrap(), job().bytes().unwrap());
    assert_eq!(Job::read(&scratch.0).err(), Some("invalid-job"));
}
