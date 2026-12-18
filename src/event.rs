use crate::Error;
use applecider::Event;
use serde_json::Value;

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
