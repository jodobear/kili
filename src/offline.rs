//! Offline public identifiers and unsigned note construction. No key handling.
use crate::Error;
use nostr::{
    event::EventId,
    key::PublicKey,
    nips::nip19::{FromBech32, ToBech32},
};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

pub fn identifier(format: &str, value: &str) -> Result<Value, Error> {
    if value.len() > 128 {
        return Err("identifier too long".into());
    }
    let result = match format {
        "npub" => PublicKey::from_hex(value)?.to_bech32()?,
        "note" => EventId::from_hex(value)?.to_bech32()?,
        "hex" if value.starts_with("npub1") => {
            let key = PublicKey::from_bech32(value)?;
            if key.to_bech32()? != value {
                return Err("noncanonical public identifier".into());
            }
            key.to_hex()
        }
        "hex" if value.starts_with("note1") => {
            let id = EventId::from_bech32(value)?;
            if id.to_bech32()? != value {
                return Err("noncanonical public identifier".into());
            }
            id.to_hex()
        }
        _ => return Err("expected npub, note or hex; only public identifiers accepted".into()),
    };
    Ok(json!({"type":"identifier", "format":format, "value":result}))
}

fn public_key(author: &str) -> Result<PublicKey, Error> {
    if author.len() != 64
        || !author
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("pubkey must be lowercase hex".into());
    }
    let key = PublicKey::from_hex(author)?;
    key.xonly()?;
    Ok(key)
}

fn decimal(s: &str) -> Result<u64, Error> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected decimal integer".into());
    }
    Ok(s.parse()?)
}

pub fn draft_args(args: &[String]) -> Result<(String, u64, u16), Error> {
    let mut author = None;
    let mut created = None;
    let mut kind = None;
    for pair in args.chunks(2) {
        if pair.len() != 2 {
            return Err("expected --pubkey HEX --created-at SEC --kind N".into());
        }
        let slot = match pair[0].as_str() {
            "--pubkey" => &mut author,
            "--created-at" => &mut created,
            "--kind" => &mut kind,
            _ => return Err("unknown draft option".into()),
        };
        if slot.replace(pair[1].clone()).is_some() {
            return Err("duplicate draft option".into());
        }
    }
    let author = author.ok_or("--pubkey required")?;
    public_key(&author)?;
    let created = decimal(&created.ok_or("--created-at required")?)?;
    let kind = u16::try_from(decimal(&kind.ok_or("--kind required")?)?)?;
    Ok((author, created, kind))
}

pub async fn draft(args: &[String]) -> Result<Value, Error> {
    // Validate all arguments before reading stdin. Content is bounded UTF-8.
    let (pubkey, created_at, kind) = draft_args(args)?;
    let content = content().await?;
    Ok(json!({"pubkey":pubkey,"created_at":created_at,"kind":kind,"tags":[],"content":content}))
}

async fn content() -> Result<String, Error> {
    let mut bytes = Vec::new();
    tokio::io::stdin()
        .take(65537)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > 65536 {
        return Err("draft content exceeds 65536 bytes".into());
    }
    String::from_utf8(bytes).map_err(|_| "draft content must be UTF-8".into())
}

#[path = "conversation.rs"]
mod conversation;

#[path = "pointers.rs"]
mod pointers;

pub async fn execute(args: Vec<String>) -> i32 {
    let result = match args.as_slice() {
        [command, format, value]
            if command == "id" && matches!(format.as_str(), "npub" | "note" | "hex") =>
        {
            identifier(format, value)
        }
        [command, rest @ ..] if command == "id" => pointers::execute(rest),
        [command, verb, rest @ ..]
            if command == "draft" && matches!(verb.as_str(), "reply" | "reaction" | "repost") =>
        {
            conversation::draft(verb, rest).await
        }
        [command, verb, rest @ ..] if command == "thread" && verb == "inspect" => {
            conversation::inspect(rest)
        }
        [command, rest @ ..] if command == "draft" => draft(rest).await,
        [command, ..] if command == "thread" => {
            Err("expected thread inspect; use kili thread --help".into())
        }
        _ => Err("expected id FORMAT VALUE or draft options; use --help".into()),
    };
    match result {
        Ok(row) => match crate::live::write(row).await {
            Ok(()) => 0,
            Err(e) => {
                crate::diagnostic(format_args!("kili: {e:?}"));
                1
            }
        },
        Err(e) => {
            crate::diagnostic(format_args!("kili: {e:?}"));
            2
        }
    }
}
