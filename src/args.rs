use applecider::{Filter, relay::RelayIdentity};

pub const HELP: &str = "applecider-cli req --author HEX --kind 1 --limit N --timeout-ms MS URL [URL ...]
applecider-cli req --live --author HEX --kind 1 --limit N --timeout-ms MS URL [URL ...]

Finite verified kind-1 notes from explicit loopback WebSocket peers.
All four options required exactly once. No implicit relays or redirects.
HEX: 64 lowercase hex digits. N: 1..=1000. MS: 1..=60000.
URLs: ws://127.0.0.1:PORT/ or ws://[::1]:PORT/, PORT 1..=65535.
1..=8 distinct URLs. No credentials, paths, queries, fragments, DNS or TLS.
JSONL stdout: event records then one relay record per source.
Newest first, ascending ID ties, dedup IDs, limit after filtering.
Exit 0: clean EOSE, including empty. 2: usage. 1: partial/failure.
EOSE describes relay termination, never coverage.
Unlike nak: required bounded filters, loopback only, verified signed events,
structured source outcomes, no signing.
--live: bounded JSONL snapshot windows and independent relay updates.
EOSE stays live. Initial EOSE deadline uses --timeout-ms.
Unix --checkpoint-in FILE / --checkpoint-out FILE: private bounded store cache.
Explicit current filters/relay grant still required. Output path must be fresh.
Stop with stdin stop newline or EOF. Final event records include sources.
Snapshots may coalesce revisions; coverage always unknown.
Output writes bounded to 500 ms. Exit 0 requires clean sources on stop.

publish --timeout-ms MS URL [URL ...]: one pre-signed event on stdin through EOF.
Input and outbound EVENT each <=65536 bytes. Original seven fields only.
ID/signature verified before contact. Same timeout and URL bounds.
JSONL per destination: type, relay, id, outcome, message.
Outcomes: accepted, rejected, unsent, unknown. Unknown never permits retry.
Exit 0 iff all accepted; 1 otherwise; 2 invalid usage/input before contact.

schedule create --job PATH --due UNIX_SECONDS --expires UNIX_SECONDS URL [URL ...]
schedule show --job PATH
schedule cancel --job PATH
schedule run --job PATH --allow-id ID --timeout-ms MS URL [URL ...]
Linux private existing parent required. Stored intent grants no execution permission.
Create verifies one pre-signed object through EOF. Same publication input/wire/URL bounds.
Show prints exact event and policy; cancel durable/idempotent. No path replacement.
Run: fresh exact ID/complete ordered destination grant, due <= now < expires, one durable attempt.
Attempted jobs never resend or cancel. No signing, daemon or retry. See docs/schedule.md.
Sign-later adds --mode sign-later to create/run. Create accepts exact five-field draft.
Run also requires --allow-pubkey HEX --correlation HEX --signer-stdio --signer-timeout-ms MS.
Host owns fresh exclusive private stdin/stdout pipes. CLI launches no signer.
One sign-request JSONL precedes terminal result; response must end with LF and EOF.
Consumed jobs never prompt or publish again, including after signer failure.

verify [--jsonl]: offline signed event verification, no relay access.
One object through EOF, or one object per LF-delimited line. <=65536 input bytes.
JSONL indexes start at 1; invalid records exit 1, usage 2, all valid 0.
SDK verifies original fields; no signing or field normalization.
APIs: req=WebSocketClient::refresh; --live=WebSocketClient::follow.
publish=pooled publish_with_timeout; verify=VerifiedEvent::try_from.
Nak-style scripts need these flags/JSONL; no drop-in compatibility claim.
Examples: applecider-cli verify < event.json
          applecider-cli verify --jsonl < events.jsonl

Example:
  applecider-cli req --author 79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798 --kind 1 --limit 20 --timeout-ms 1000 ws://127.0.0.1:7777/
";

pub enum Command {
    Schedule(Vec<String>),
    Request(Box<Args>),
    Verify { jsonl: bool },
}

pub struct Args {
    pub live: bool,
    pub publish: bool,
    pub filter: Filter,
    pub limit: usize,
    pub timeout: u64,
    pub urls: Vec<String>,
    pub checkpoint_in: Option<std::path::PathBuf>,
    pub checkpoint_out: Option<std::path::PathBuf>,
}

impl Args {
    pub fn parse(args: Vec<String>) -> Result<Option<Command>, &'static str> {
        if args == ["--help"]
            || args == ["-h"]
            || args == ["req", "--help"]
            || args == ["publish", "--help"]
            || args == ["verify", "--help"]
            || args == ["schedule", "--help"]
        {
            return Ok(None);
        }
        if args.first().map(String::as_str) == Some("verify") {
            return match args.as_slice() {
                [_] => Ok(Some(Command::Verify { jsonl: false })),
                [_, flag] if flag == "--jsonl" => Ok(Some(Command::Verify { jsonl: true })),
                _ => Err("expected verify [--jsonl]; use --help"),
            };
        }
        if args.first().map(String::as_str) == Some("schedule") {
            return Ok(Some(Command::Schedule(args.into_iter().skip(1).collect())));
        }
        let publish = args.first().map(String::as_str) == Some("publish");
        if !publish && args.first().map(String::as_str) != Some("req") {
            return Err("expected req, publish, verify or schedule; use --help");
        }
        let (mut author, mut kind, mut limit, mut timeout) = (None, None, None, None);
        let (mut checkpoint_in, mut checkpoint_out) = (None, None);
        let mut urls = Vec::new();
        let mut live = false;
        let mut it = args.into_iter().skip(1);
        while let Some(arg) = it.next() {
            if arg == "--live" {
                if publish || live {
                    return Err("duplicate option");
                }
                live = true;
                continue;
            }
            let slot = match arg.as_str() {
                "--checkpoint-in" => Some(&mut checkpoint_in),
                "--checkpoint-out" => Some(&mut checkpoint_out),
                "--author" => Some(&mut author),
                "--kind" => Some(&mut kind),
                "--limit" => Some(&mut limit),
                "--timeout-ms" => Some(&mut timeout),
                _ => None,
            };
            if publish && matches!(arg.as_str(), "--author" | "--kind" | "--limit") {
                return Err("unknown publication option");
            }
            if let Some(slot) = slot {
                if slot.is_some() {
                    return Err("duplicate option");
                }
                *slot = Some(it.next().ok_or("missing option value")?);
            } else {
                if arg.starts_with('-') {
                    return Err("unknown option");
                }
                let url = relay_url(&arg)?;
                if urls.iter().any(|s| s == &url) {
                    return Err("duplicate relay URL");
                }
                urls.push(url);
                if urls.len() > 8 {
                    return Err("at most 8 relays");
                }
            }
        }
        if checkpoint_in.is_some() || checkpoint_out.is_some() {
            if !cfg!(unix) || publish || !live {
                return Err("checkpoints require Unix req --live");
            }
            if checkpoint_in.as_deref() == Some("") || checkpoint_out.as_deref() == Some("") {
                return Err("checkpoint path required");
            }
        }
        let timeout = number(&timeout.ok_or("--timeout-ms required")?, 60000)?;
        if urls.is_empty() {
            return Err("explicit relay URL required");
        }
        if publish {
            return Ok(Some(Command::Request(Box::new(Self {
                live: false,
                publish,
                filter: Filter::default(),
                limit: 1,
                timeout,
                urls,
                checkpoint_in: None,
                checkpoint_out: None,
            }))));
        }
        let author = author.ok_or("--author required")?;
        if author.len() != 64
            || !author
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("author must be 64 lowercase hex digits");
        }
        if kind.as_deref() != Some("1") {
            return Err("--kind 1 required");
        }
        let limit = number(&limit.ok_or("--limit required")?, 1000)? as usize;
        Ok(Some(Command::Request(Box::new(Self {
            live,
            publish,
            filter: Filter {
                authors: Some(vec![author]),
                kinds: Some(vec![1]),
                limit: Some(limit),
                ..Default::default()
            },
            limit,
            timeout,
            urls,
            checkpoint_in: checkpoint_in.map(Into::into),
            checkpoint_out: checkpoint_out.map(Into::into),
        }))))
    }
}

fn number(s: &str, max: u64) -> Result<u64, &'static str> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected positive decimal integer");
    }
    let n = s.parse::<u64>().map_err(|_| "integer out of bounds")?;
    if n == 0 || n > max {
        return Err("integer out of bounds");
    }
    Ok(n)
}

// Explicit input port is required even though canonical port 80 disappears.
pub fn relay_url(arg: &str) -> Result<String, &'static str> {
    let address = arg
        .strip_prefix("ws://")
        .ok_or("loopback ws URL required")?;
    let port = address
        .strip_prefix("127.0.0.1:")
        .or_else(|| address.strip_prefix("[::1]:"))
        .and_then(|s| s.strip_suffix('/'))
        .ok_or("expected ws://127.0.0.1:PORT/ or ws://[::1]:PORT/")?;
    number(port, 65535)?;
    RelayIdentity::try_new(arg)
        .map(|url| url.as_str().to_owned())
        .map_err(|_| "invalid relay URL")
}
