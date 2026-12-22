use crate::Error;
use applecider::Event;
use serde_json::{Value, json};

// Same strict signed-object policy for publication and offline verification.
pub fn parse(bytes: &[u8]) -> Result<Event, Error> {
    // SDK decoder rejects repeated known fields, including escaped aliases.
    let event: Event = serde_json::from_slice(bytes)?;
    let value: Value = serde_json::from_slice(bytes)?;
    let object = value.as_object().ok_or("expected event object")?;
    if object.len() != 7
        || object.keys().any(|key| {
            ![
                "id",
                "pubkey",
                "created_at",
                "kind",
                "tags",
                "content",
                "sig",
            ]
            .contains(&key.as_str())
        })
    {
        return Err("expected original seven event fields only".into());
    }
    Ok(event)
}

// Compute the signed frame size before approval. The placeholder has the
// exact encoded width of a signature and must never be sent as a signed event.
pub fn project(
    mut value: Value,
    typed: &nostr::event::UnsignedEvent,
) -> Result<Event, &'static str> {
    value["id"] = json!(typed.compute_id().to_hex());
    value["sig"] = json!("0".repeat(128));
    let event = parse(&serde_json::to_vec(&value).map_err(|_| "invalid-event")?)
        .map_err(|_| "invalid-event")?;
    if event.tags.iter().any(Vec::is_empty) {
        return Err("invalid-event");
    }
    if applecider::relay::ClientMessage::Event(event.clone())
        .to_json()
        .map_err(|_| "invalid-event")?
        .len()
        > 65536
    {
        return Err("too-large");
    }
    Ok(event)
}
