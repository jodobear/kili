use crate::Error;
use applecider::{VerifiedEvent, VerifyErrorKind};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

fn result(bytes: &[u8], oversized: bool, index: u64) -> Value {
    let checked = if oversized {
        Err("too-large")
    } else {
        crate::event::parse(bytes)
            .map_err(|_| "invalid-event")
            .and_then(|event| {
                VerifiedEvent::try_from(event).map_err(|error| match error.kind() {
                    VerifyErrorKind::IdMismatch => "id-mismatch",
                    VerifyErrorKind::InvalidSignature => "invalid-signature",
                    VerifyErrorKind::MalformedId => "malformed-id",
                    VerifyErrorKind::MalformedPubkey => "malformed-pubkey",
                    VerifyErrorKind::MalformedSig => "malformed-signature",
                    VerifyErrorKind::KindOutOfRange => "kind-out-of-range",
                    VerifyErrorKind::EmptyTag { .. } => "empty-tag",
                    _ => "verification-failed",
                })
            })
    };
    let (id, error) = match checked {
        Ok(event) => (Some(event.as_event().id.clone()), None),
        Err(code) => (None, Some(code)),
    };
    json!({"type":"verify", "index":index, "valid":id.is_some(), "id":id, "error":error})
}

async fn emit(bytes: &[u8], oversized: bool, index: &mut u64) -> Result<bool, Error> {
    *index = index.checked_add(1).ok_or("verification index exhausted")?;
    let row = result(bytes, oversized, *index);
    let valid = row["valid"] == true;
    crate::live::write(row).await?;
    Ok(valid)
}

async fn run(jsonl: bool) -> Result<bool, Error> {
    let mut input = tokio::io::stdin();
    let mut chunk = [0; 4096];
    let mut bytes = Vec::with_capacity(65536);
    let mut oversized = false;
    let mut index = 0;
    let mut clean = true;
    loop {
        let n = input.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        for byte in &chunk[..n] {
            if jsonl && *byte == b'\n' {
                clean &= emit(&bytes, oversized, &mut index).await?;
                bytes.clear();
                oversized = false;
            } else if bytes.len() < 65536 {
                bytes.push(*byte);
            } else {
                // Drain the rest of this record without retaining it. A later
                // LF starts a fresh bounded record, even after invalid UTF-8.
                oversized = true;
            }
        }
    }
    if !jsonl || !bytes.is_empty() || oversized {
        clean &= emit(&bytes, oversized, &mut index).await?;
    }
    Ok(clean && index != 0)
}

pub async fn execute(jsonl: bool) -> i32 {
    tokio::select! {
        result = run(jsonl) => match result {
            Ok(true) => 0,
            Ok(false) => 1,
            // Error text can come from OS stdio, never from event input.
            Err(_) => { crate::diagnostic(format_args!("applecider-cli: verification input/output failed")); 1 }
        },
        _ = tokio::signal::ctrl_c() => {
            crate::diagnostic(format_args!("applecider-cli: verification interrupted"));
            1
        }
    }
}
