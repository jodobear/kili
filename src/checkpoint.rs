//! Opt-in Unix cache files. Trusted immutable paths, never execution grants.
use crate::{Error, STORE_CAPACITY, args::Args};
use applecider::{store::EventStore, streams::Capacity};
use std::{
    fs, io,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Component, Path, PathBuf},
};

pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;

fn private_parent(path: &Path) -> Result<(), Error> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("checkpoint path cannot contain parent traversal".into());
    }
    let clean: PathBuf = path.components().collect();
    let path = clean.as_path();
    if path.file_name().is_none() {
        return Err("checkpoint needs a filename".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let meta = fs::symlink_metadata(parent)?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err("checkpoint parent must be a trusted private directory".into());
    }
    Ok(())
}

fn absent(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err("checkpoint output or staging path already exists".into()),
    }
}

pub(crate) fn prepare(args: &Args) -> Result<EventStore, Error> {
    if let Some(path) = &args.checkpoint_out {
        let raw = path.as_os_str().as_bytes();
        if raw.ends_with(b"/") || raw.ends_with(b"/.") || raw == b"." {
            return Err("checkpoint output needs a file spelling".into());
        }
        private_parent(path)?;
        absent(path)?;
        let mut name = path
            .file_name()
            .ok_or("checkpoint needs a filename")?
            .to_os_string();
        name.push(".tmp");
        absent(&path.with_file_name(name))?;
    }
    let store = if let Some(path) = &args.checkpoint_in {
        private_parent(path)?;
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
            return Err("checkpoint input must be a trusted private regular file".into());
        }
        let store = EventStore::load_checkpoint(path, MAX_BYTES)?;
        if store.len() > STORE_CAPACITY {
            return Err("checkpoint exceeds CLI retained-event limit".into());
        }
        store
    } else {
        EventStore::new()
    };
    Ok(store.with_event_capacity(Capacity::new(STORE_CAPACITY)?))
}
