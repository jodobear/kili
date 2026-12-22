//! Offline drafts and bounded inspection of user-supplied signed events.
use super::{content, decimal, public_key};
use crate::Error;
use applecider::{
    VerifiedEvent,
    event::{ReplyTarget, note_ancestry, reaction_draft, reply_draft, repost_draft},
    relay::RelayIdentity,
};
use serde_json::{Value, json};
use std::{collections::HashMap, fs::File, io::Read};

fn read(path: &str, limit: u64) -> Result<Vec<u8>, Error> {
    if !std::path::Path::new(path).is_file() {
        return Err("expected a regular event file".into());
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err("event input exceeds byte limit".into());
    }
    Ok(bytes)
}

fn verify(bytes: &[u8]) -> Result<VerifiedEvent, Error> {
    let event = crate::event::parse(bytes).map_err(|_| "invalid event object")?;
    VerifiedEvent::try_from(event).map_err(|_| "event verification failed".into())
}

fn target(file: Option<&str>) -> Result<VerifiedEvent, Error> {
    verify(&read(file.ok_or("missing event file")?, 65536)?)
}

pub(super) async fn draft(verb: &str, args: &[String]) -> Result<Value, Error> {
    let (mut author, mut created, mut root, mut parent, mut event, mut relay) =
        (None, None, None, None, None, None);
    let mut generic = false;
    let mut mentions = Vec::new();
    let mut args = args.iter().map(String::as_str);
    while let Some(flag) = args.next() {
        if flag == "--generic" && verb == "repost" && !generic {
            generic = true;
            continue;
        }
        let value = args.next().ok_or("missing draft option value")?;
        let slot = match flag {
            "--pubkey" => &mut author,
            "--created-at" => &mut created,
            "--root" if verb == "reply" => &mut root,
            "--parent" if verb == "reply" => &mut parent,
            "--mention" if verb == "reply" => {
                mentions.push(public_key(value)?);
                continue;
            }
            "--event" if verb != "reply" => &mut event,
            "--relay" if verb == "repost" => &mut relay,
            _ => return Err("unknown draft option".into()),
        };
        if slot.replace(value).is_some() {
            return Err("duplicate draft option".into());
        }
    }
    let author = public_key(author.ok_or("--pubkey required")?)?;
    let created = decimal(created.ok_or("--created-at required")?)?;
    // Check targets before waiting for content. The builders leave the ID unset.
    let mut draft = match verb {
        "reply" => reply_draft(
            author,
            created,
            "",
            ReplyTarget {
                root: &target(root)?,
                parent: &target(parent)?,
            },
            &mentions,
        )?,
        "reaction" => reaction_draft(author, created, &target(event)?, "")?,
        "repost" => {
            let event = target(event)?;
            if generic == (event.as_event().kind == 1) {
                return Err("use --generic only for non-note reposts".into());
            }
            let hint = RelayIdentity::try_new(relay.ok_or("--relay required")?)
                .map_err(|_| "invalid relay hint")?;
            repost_draft(author, created, &event, &hint)?
        }
        _ => return Err("unknown draft form".into()),
    };
    if verb != "repost" {
        draft.content = content().await?;
    }
    let fields = serde_json::to_value(&draft)?;
    crate::event::project(fields.clone(), &draft)?;
    Ok(fields)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Resolved,
    Unresolved,
    Invalid,
    Excluded,
}

// A marked root is a claim. Walk the supplied, verified parents before
// including a row. Memoize paths so reverse-ordered inputs stay linear.
fn classify<'a>(
    id: &'a str,
    root: &str,
    notes: &HashMap<&str, &'a VerifiedEvent>,
    resolved: &mut HashMap<&'a str, Position>,
) -> Position {
    use Position::*;
    let mut path = Vec::new();
    let mut current = id;
    let end = loop {
        if current == root {
            break Resolved;
        }
        if let Some(&known) = resolved.get(current) {
            break known;
        }
        let Some(note) = notes.get(current) else {
            break Unresolved;
        };
        if note.as_event().kind != 1 {
            break Excluded;
        }
        match note_ancestry(note) {
            Ok(Some(ancestry)) if ancestry.root == root => {
                // Revisiting the active path is invalid ancestry.
                resolved.insert(current, Invalid);
                path.push(current);
                current = ancestry.parent;
            }
            Ok(_) => break Excluded,
            Err(_) => break Invalid,
        }
    };
    let result = if end == Excluded && !path.is_empty() {
        Invalid
    } else {
        end
    };
    for key in path {
        resolved.insert(key, result);
    }
    result
}

pub(super) fn inspect(args: &[String]) -> Result<Value, Error> {
    let (mut root, mut events, mut limit) = (None, None, None);
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return Err("missing thread option value".into());
        };
        let slot = match flag.as_str() {
            "--root" => &mut root,
            "--events" => &mut events,
            "--limit" => &mut limit,
            _ => return Err("unknown thread option".into()),
        };
        if slot.replace(value.as_str()).is_some() {
            return Err("duplicate thread option".into());
        }
    }
    let limit = decimal(limit.ok_or("--limit required")?)?;
    if !(1..=1000).contains(&limit) {
        return Err("thread limit must be 1..=1000".into());
    }
    let root = target(root)?;
    if note_ancestry(&root)?.is_some() {
        return Err("expected a top-level root".into());
    }
    let root = root.as_event();
    let input = read(events.ok_or("--events required")?, 1048576)?;
    let text = std::str::from_utf8(&input)?;
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (index, line) in text.lines().enumerate() {
        if index >= 1000 {
            return Err("too many event rows".into());
        }
        let note = verify(line.as_bytes())?;
        let id = &note.as_event().id;
        if id != &root.id && seen.insert(id.clone()) {
            rows.push(note);
        }
    }
    let notes = rows.iter().map(|n| (n.as_event().id.as_str(), n)).collect();
    let mut resolved = HashMap::new();
    let mut eligible = vec![root];
    let mut invalid = Vec::new();
    let mut unresolved = Vec::new();
    let mut excluded = 0;
    for note in &rows {
        let event = note.as_event();
        match classify(&event.id, &root.id, &notes, &mut resolved) {
            Position::Resolved => eligible.push(event),
            Position::Invalid => invalid.push(&event.id),
            Position::Unresolved => unresolved.push(&event.id),
            Position::Excluded => excluded += 1,
        }
    }
    eligible[1..].sort_unstable_by_key(|e| (e.created_at, &e.id));
    let omitted = eligible.len().saturating_sub(limit as usize);
    eligible.truncate(limit as usize);
    Ok(
        json!({"type":"thread","root":root.id,"events":eligible,"invalid":invalid,
        "unresolved":unresolved,"excluded":excluded,"omitted":omitted,"coverage":"unknown"}),
    )
}
