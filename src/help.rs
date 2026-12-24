pub const MAIN: &str = r#"kili <command> [options]

Commands:
  req       Read verified events from explicit relays.
  filter    Print an offline finite JSON filter.
  fetch     Fetch verified events with time/tag selectors.
  count     Count distinct selected IDs, not historical coverage.
  profile   Read the current verified profile and its sightings.
  verify    Verify signed events offline from stdin.
  id        Convert and inspect public identifiers offline.
  draft     Prepare an unsigned event offline.
  thread    Inspect a verified conversation from local files.
  publish   Send one pre-signed event to explicit loopback destinations.
  serve     Run a scripted loopback relay.
  schedule  Store, inspect, cancel or run a Linux publication job.

Help:
  kili COMMAND --help

Use 1 to 8 loopback ws:// URLs. Only finite req, fetch, count and profile
allow --public-read wss://host.name/ per relay instead. No defaults, redirects,
keys or signing. JSONL results go to stdout, diagnostics to stderr.
Check exit status as well as results. Unknown publication outcomes never permit
automatic retry. Stored jobs and checkpoints grant no execution permission.

Example, with a caller-supplied signed event file:
  kili verify < signed-event.json

Use --help or -h for this index. Command help lists limits and exit status.
"#;

const SERVE: &str = r#"Usage:
  kili serve --scenario PATH

Inputs and limits:
  One JSON script up to 1 MiB. Validate signed fixtures before binding.
  Bind 127.0.0.1 on an ephemeral port, one client at a time.
  Copy the ready record's URL unchanged. Keep stdin open while serving.
  Enter stop or send EOF to cancel pending replies and close the listener.
  Each process has independent state. See relay/README.md for script modes.

Examples:
  kili serve --scenario relay/scenarios/read.json

Exit status:
  0: clean shutdown. JSONL records go to stdout.
  2: invalid input or relay failure. Diagnostics go to stderr.
"#;

const REQ: &str = r#"Usage:
  kili req [--live] --author HEX --kind KIND --limit N --timeout-ms MS URL [URL ...]
  Add --checkpoint-in FILE and/or --checkpoint-out FILE only with Unix --live.

Inputs and limits:
  All four filter/timeout options required exactly once.
  KIND: decimal 0..=65535. HEX: 64 lowercase hex digits. N: 1..=1000. MS: 1..=60000.
  1 to 8 distinct ws://127.0.0.1:PORT/ or ws://[::1]:PORT/ URLs, PORT 1..=65535.
  Finite only: replace all URLs with 1 to 8 distinct --public-read wss://host.name/
  pairs. Use lowercase DNS names, root slash and no explicit port. No mixing
  with loopback, credentials, queries, fragments, redirects or relay hints.
  Public relays see your IP and filter. No AUTH or retries.

Results:
  Finite: verified event records, then one relay record per source, on stdout.
  Newest first, ascending ID ties, dedup IDs, limit after filtering.
  EOSE describes relay termination, never coverage. Coverage stays unknown.
  --live: bounded snapshot windows and independent relay updates. EOSE stays live.
  Initial EOSE deadline uses --timeout-ms. Stop with stdin stop newline, EOF or Ctrl-C.
  Snapshots may coalesce revisions. Final event records include source sightings.
  Output writes have a 500 ms budget. Diagnostics go to stderr.

Checkpoints:
  Trusted private paths, existing private parent, fresh output and staging paths.
  At most 16 MiB encoded and 8192 retained events. Unix only.
  Input is a bounded store cache, never a relay grant or fresh-run outcome.
  Supply current filters and URLs on every restart. Restored rows still filter.
  Graceful stop retires readers/workers before save. Save failure exits 1.
  Inspect destination/staging after failure or crash before choosing a fresh path.
  A crash may leave a published checkpoint. See docs/live-req.md for boundaries.

Examples:
  Set AUTHOR to a 64-digit lowercase author key and RELAY to an owned loopback URL.
  First command is finite. For live commands, keep stdin open, then type stop.
  Run in a trusted private directory. First live command creates cache-a;
  second restores it and saves to fresh cache-b. Neither command grants permission.
  kili req --author "$AUTHOR" --kind 1 --limit 20 --timeout-ms 1000 "$RELAY"
  kili req --live --checkpoint-out cache-a --author "$AUTHOR" --kind 1 --limit 20 --timeout-ms 1000 "$RELAY"
  kili req --live --checkpoint-in cache-a --checkpoint-out cache-b --author "$AUTHOR" --kind 1 --limit 20 --timeout-ms 1000 "$RELAY"

Exit status:
  0: clean EOSE for finite, clean sources and successful save on live stop.
  1: partial/failure, checkpoint refusal/save error, interruption or output failure.
  2: invalid usage before contact. Stale cache never authorizes a connection.
  Unlike nak: required bounded filters, explicit relays, verified signed events,
  structured source outcomes, no signing. No drop-in compatibility claim.
"#;

const VERIFY: &str = r#"Usage:
  kili verify [--jsonl]

Inputs and limits:
  Offline. No relay access, keys or signing. Read signed events from stdin.
  Default: one JSON object through EOF, including pretty JSON.
  --jsonl: one object per LF-delimited line. Last line may omit LF.
  Each object/record <=65536 bytes including whitespace, excluding JSONL LF.
  No overall JSONL stream limit or input deadline. Empty input fails.
  Exact original seven fields only. Reject duplicate, unknown and missing fields.
  Verify original ID/signature. No field normalization.

Results:
  JSONL verification records on stdout, indexes starting at 1. Valid records
  include verified ID. Invalid records report errors, never echo input.
  --jsonl continues after invalid records. Check final exit status.
  Output writes have a 500 ms budget. Diagnostics go to stderr.

Examples:
  Supply signed-event.json and LF-delimited signed-events.jsonl yourself.
  kili verify < signed-event.json
  kili verify --jsonl < signed-events.jsonl

Exit status:
  0: every record valid and output completed.
  1: invalid/empty input, interruption or I/O failure. 2: invalid usage.
  See docs/verify.md for record and error fields.
"#;

const PUBLISH: &str = r#"Usage:
  kili publish --timeout-ms MS URL [URL ...]

Inputs and limits:
  One pre-signed event on stdin through EOF. No keys or signing.
  Input and encoded outbound EVENT each <=65536 bytes. Original seven fields only.
  Verify ID/signature before contact. Invalid input exits 2 without contact.
  MS: 1..=60000. 1 to 8 distinct canonical loopback WebSocket destinations:
  ws://127.0.0.1:PORT/ or ws://[::1]:PORT/, PORT 1..=65535.
  No DNS, TLS, credentials, paths, queries, fragments, redirects or implicit relays.

Results:
  One JSONL record per destination in argument order: type, relay, id, outcome,
  message. Outcomes: accepted, rejected, unsent, unknown.
  Accepted means matching positive ACK, never global delivery or persistence.
  Lost ACK, disconnect or interruption after possible send can mean unknown.
  Unknown never permits automatic retry. Caller must inspect and decide policy.
  Diagnostics go to stderr. Output failure may follow a send; inspect before retry.

Examples:
  Set RELAY to an owned loopback destination. Supply a pre-signed event file.
  kili publish --timeout-ms 1000 "$RELAY" < signed-event.json

Exit status:
  0: all destinations accepted and output/cleanup succeeded.
  1: other outcomes or operational failure. 2: invalid usage/input before contact.
  See docs/publish.md for uncertainty and byte/framing rules.
"#;

const SCHEDULE: &str = r#"Usage:
  kili schedule create --job PATH --due UNIX_SECONDS --expires UNIX_SECONDS URL [URL ...]
  kili schedule show --job PATH
  kili schedule cancel --job PATH
  kili schedule run --job PATH --allow-id ID --timeout-ms MS URL [URL ...]

Inputs and limits:
  Linux only. Existing trusted private parent, absent child job path for create.
  No replacement, daemon, automatic execution, retries or resumed suffix.
  Default create reads one verified pre-signed object through EOF. Input and
  encoded outbound EVENT each <=65536 bytes, original seven fields only.
  Unix seconds are explicit decimal u64, expires > due. Run requires due <= now < expires.
  MS: 1..=60000. 1 to 8 distinct canonical ws://127.0.0.1:PORT/ or
  ws://[::1]:PORT/ URLs, PORT 1..=65535. No DNS, TLS, credentials or non-root paths.
  No queries, fragments or redirects. No implicit destinations.

Authorization and recovery:
  Stored intent grants no execution permission. Host must independently authorize
  exact ID and complete ordered destination list for every run after restart.
  Never infer permission from show, job state or a previously successful grant.
  Run makes one durable attempt. Attempted/consumed jobs never resend or cancel,
  even after unsent, unknown, crash, signer failure or later regrant.
  Show inspects exact event/policy. Cancel is idempotent before attempt.
  Storage/output failure may follow commit or send. Inspect before further action.

Sign-later:
  Add --mode sign-later to create and run. Create accepts an exact five-field draft.
  Run also requires --allow-pubkey HEX --correlation HEX --signer-stdio
  --signer-timeout-ms MS. Host supplies fresh exclusive private stdin/stdout pipes,
  independent current authorization and a verified signed response. CLI launches
  no signer and handles no keys. One sign-request JSONL precedes terminal result;
  response must end with LF and EOF. Use docs/schedule-host.md and docs/schedule.md.

Examples:
  Run in a trusted private directory with existing mode-0700 jobs parent.
  Supply signed-event.json and RELAY. First three commands store, inspect, cancel
  an intentionally expired example. For run, host must separately prepare jobs/ready
  with a current window and authorize APPROVED_ID and the complete ordered RELAY list.
  kili schedule create --job jobs/note --due 1 --expires 2 "$RELAY" < signed-event.json
  kili schedule show --job jobs/note
  kili schedule cancel --job jobs/note
  kili schedule run --job jobs/ready --allow-id "$APPROVED_ID" --timeout-ms 1000 "$RELAY"

Exit status:
  JSONL results go to stdout, diagnostics to stderr. Check error and state fields.
  0: operation/output complete, run also requires all destinations accepted.
  1: operational refusal/failure, not-due, expired, cancelled or already-attempted.
  2: invalid arguments/policy/event, too large or permission-denied.
  Unknown never permits retry. See docs/schedule.md for storage/recovery boundaries.
"#;

pub fn command(args: &[String]) -> Option<&'static str> {
    match args {
        [name, form, flag]
            if flag == "--help"
                && name == "draft"
                && matches!(form.as_str(), "reply" | "reaction" | "repost") =>
        {
            Some(TYPED)
        }
        [name, form, flag] if flag == "--help" && name == "thread" && form == "inspect" => {
            Some(THREAD)
        }
        [name, flag] if flag == "--help" => match name.as_str() {
            "filter" => Some(FILTER),
            "fetch" => Some(FETCH),
            "count" => Some(COUNT),
            "profile" => Some(PROFILE),
            "id" => Some(ID),
            "draft" => Some(DRAFT),
            "thread" => Some(THREAD),
            "serve" => Some(SERVE),
            "req" => Some(REQ),
            "verify" => Some(VERIFY),
            "publish" => Some(PUBLISH),
            "schedule" => Some(SCHEDULE),
            _ => None,
        },
        _ => None,
    }
}

const ID: &str = r#"Usage:
  kili id npub HEX
  kili id note HEX
  kili id hex BECH32
  kili id nevent ID [--author HEX] [--kind N] [--relay URL ...]
  kili id nprofile PUBKEY [--relay URL ...]
  kili id naddr IDENTIFIER --author HEX --kind N [--relay URL ...]
  kili id inspect CODE
  kili id preview POINTER

Inputs and limits:
  Legacy npub/note/hex: at most 128 bytes. No nsec or secret keys.
  Hex input accepts either case for legacy npub/note encoding.
  Decoding requires canonical lowercase npub/note. Pointer public keys, including
  --author, require lowercase hex.
  Public pointers: 1023 encoded bytes, 8 relay hints, 255 bytes per TLV field.
  Kinds 0..=65535. Inspection preserves TLV field values in any valid order.
  Relay hints are data only, never contact permission. No network operations.
  preview takes exactly one pointer, no flags or relay grants. Use kili id --help.
  preview accepts nevent/naddr and emits {"type":"lookup-preview","filter":{...},"relay_hints":[...]}.
  The filter preserves every identity constraint, including an explicit empty #d.
  Hints retain input order and repeats. No lookup, DNS, connection, signing or writes.
  The preview grants no permission or completeness; it does not validate event matches.
  inspect emits a structured value; encoders emit a string value.
  Other id forms emit JSONL {"type":"identifier","format":"npub|note|hex|nevent|nprofile|naddr","value":"..."} on stdout.

Examples:
  kili id npub 79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798

Exit status:
  0: success. 2: invalid input. 1: output failure. Diagnostics go to stderr.
"#;
const DRAFT: &str = r#"Usage:
  kili draft --pubkey HEX --created-at SEC --kind N
  See kili draft reply --help for replies, reactions and reposts.

Inputs and limits:
  Unsigned event JSON on stdout, empty tags. UTF-8 stdin content: at most 65536 bytes.
  Explicit lowercase public key, decimal timestamp and kind 0..=65535 required.
  No secret keys, signature, ID, relay contacts or authorization.
  Raw content fitting this limit may not fit scheduling. Encoded signed EVENT limit:
  65536 bytes, including JSON escaping, fields and signature. The example host's
  policy file also has a separate 65536-byte limit. These are not content budgets.

Examples:
  printf hello | kili draft --pubkey 79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798 --created-at 60 --kind 1

Exit status:
  0: success. 2: invalid input. 1: output failure. Diagnostics go to stderr.
"#;

const FILTER: &str = r#"Usage:
  kili filter --author HEX --kind KIND --limit N [--since SEC] [--until SEC] [--tag NAME VALUE]

Inputs and limits:
  Author is 64 lowercase hex digits; kind 0..=65535; limit 1..=1000.
  Since/until are inclusive unsigned 64-bit seconds; inverted intervals refuse.
  At most one --tag: one ASCII letter, one literal value up to 255 UTF-8 bytes.
  Empty d is valid; commas never split values.
  Offline JSON only; no timeout, URLs, connections or grants.

Results:
  One JSON filter, without an envelope. Use the same selectors for fetch/count.

Examples:
  kili filter --author "$AUTHOR" --kind 30023 --limit 2 --since 0 --until 1700003215 --tag d article-one

Exit status:
  0: output written. 1: output failure. 2: invalid arguments.
  Stdout carries data; stderr carries diagnostics. Invalid input fails before contact.
"#;

const FETCH: &str = r#"Usage:
  kili fetch --author HEX --kind KIND --limit N [--since SEC] [--until SEC] [--tag NAME VALUE] --timeout-ms MS URL [URL ...]
  kili fetch --replies-to ROOT_HEX --limit N --timeout-ms MS URL [URL ...]

Inputs and limits:
  --replies-to takes a 64-digit lowercase hex event ID. Fetch verified kind 1
  notes from any author with an e tag naming that ID. No other selectors.
  Mentions can match. Use thread inspect to check parent chains offline.
  Author is 64 lowercase hex digits; kind 0..=65535; limit 1..=1000.
  Since/until are inclusive unsigned 64-bit seconds; inverted intervals refuse.
  At most one --tag: one ASCII letter, one literal value up to 255 UTF-8 bytes.
  Empty d is valid; commas never split values.
  MS: 1..=60000. Supply 1 to 8 distinct explicit numeric-loopback ws:// URLs.
  Or replace all URLs with 1 to 8 distinct --public-read wss://host.name/ pairs.
  Use lowercase DNS names, root slash and no explicit port. No mixing with loopback.
  Public relays see your IP and filter. No AUTH, redirects, hints, checkpoints,
  implicit relays or retries.

Results:
  JSONL event rows include the signed event and its sources. One relay row
  per URL follows in argument order. See docs/req.md for the full schema.
  Keep verified events on partial reads. Reject truncated rows or missing
  relay records. Check each relay's clean flag and the
  shared retention_uncertain flag. If true, even clean relays give exit 1.
  A clean empty result has only relay rows and exits 0. Coverage stays unknown.

Examples:
  kili fetch --author "$AUTHOR" --kind 30023 --limit 2 --since 0 --until 1700003215 --tag d article-one --timeout-ms 1000 "$RELAY"

Exit status:
  0: clean finite result. 1: partial, interrupted or output failure. 2: invalid arguments.
  EOSE never proves historical completeness.
  Stdout carries data; stderr carries diagnostics. Invalid input fails before contact.
"#;

const COUNT: &str = r#"Usage:
  kili count --author HEX --kind KIND --limit N [--since SEC] [--until SEC] [--tag NAME VALUE] --timeout-ms MS URL [URL ...]

Inputs and limits:
  Author is 64 lowercase hex digits; kind 0..=65535; limit 1..=1000.
  Since/until are inclusive unsigned 64-bit seconds; inverted intervals refuse.
  At most one --tag: one ASCII letter, one literal value up to 255 UTF-8 bytes.
  Empty d is valid; commas never split values.
  MS: 1..=60000. Supply 1 to 8 distinct explicit numeric-loopback ws:// URLs.
  Or replace all URLs with 1 to 8 distinct --public-read wss://host.name/ pairs.
  Use lowercase DNS names, root slash and no explicit port. No mixing with loopback.
  Public relays see your IP and filter. No AUTH, redirects, hints, checkpoints,
  implicit relays or retries.

Results:
  One count/limit/coverage JSONL row then ordered per-source evidence, no events.
  Count distinct verified selected IDs after the limit, not accepted frames,
  protocol COUNT or a historical total. Partial/dirty sources preserve partial count.

Examples:
  kili count --author "$AUTHOR" --kind 30023 --limit 2 --since 0 --until 1700003215 --tag d article-one --timeout-ms 1000 "$RELAY"

Exit status:
  0: clean finite result. 1: partial, interrupted or output failure. 2: invalid arguments.
  Empty clean count is zero. EOSE never proves historical completeness.
  Stdout carries data; stderr carries diagnostics. Invalid input fails before contact.
"#;

const PROFILE: &str = r#"Usage:
  kili profile --author HEX --timeout-ms MS URL [URL ...]

Inputs and limits:
  Author is 64 lowercase hex digits. Wire filter is kind 0 and limit 1.
  Profile refuses extra selectors, live flags and checkpoints.
  MS: 1..=60000. Supply 1 to 8 distinct explicit numeric-loopback ws:// URLs.
  Or replace all URLs with 1 to 8 distinct --public-read wss://host.name/ pairs.
  Use lowercase DNS names, root slash and no explicit port. No mixing with loopback.
  Public relays see your IP and filter. No AUTH, redirects, hints, checkpoints,
  implicit relays or retries.

Results:
  At most one current signed event with winner-specific sources, then relay evidence.
  Current malformed metadata stays current; no fallback. Clean miss has no event row.

Examples:
  kili profile --author "$AUTHOR" --timeout-ms 1000 "$RELAY"

Exit status:
  0: clean finite result. 1: partial, interrupted or output failure. 2: invalid arguments.
  EOSE never proves historical completeness.
  Stdout carries data; stderr carries diagnostics. Invalid input fails before contact.
"#;

const TYPED: &str = r#"Usage:
  kili draft reply --pubkey HEX --created-at SEC --root FILE --parent FILE [--mention HEX ...]
  kili draft reaction --pubkey HEX --created-at SEC --event FILE
  kili draft repost --pubkey HEX --created-at SEC --event FILE --relay URL [--generic]

Inputs and limits:
  Use lowercase public keys and a decimal timestamp. Each target is a signed
  event file up to 65536 bytes. For a direct reply use the root twice. Replies
  check the parent's marked root claim, without fetching earlier ancestors.
  Replies and reactions consume UTF-8 stdin through EOF, at most 65536 bytes.
  Reposts ignore stdin. Non-note targets require --generic. Protected targets
  produce empty repost content. The relay hint grants no connection permission.
  Output is an unsigned five-field draft. The projected signed EVENT, including
  JSON escaping, must fit 65536 bytes. Scheduling also limits its input to
  65536 bytes. Output escaping of control characters can exceed that separate
  limit. No signing, scheduling or network access.

Examples:
  printf 'Thanks' | kili draft reply --pubkey 79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798 --created-at 120 --root root.json --parent root.json

Exit status:
  0: success. 2: invalid input. 1: output failure.
"#;

const THREAD: &str = r#"Usage:
  kili thread inspect --root FILE --events JSONL --limit N [--missing-parents]

Inputs and limits:
  Signed top-level note up to 65536 bytes. Verify every event row, including
  duplicates, up to 1000 rows and 1048576 bytes total. No stdin or network.
  Return root first, then replies with verified parent chains, oldest first
  with ascending ID ties. Limit 1..=1000 includes root. Report invalid chains,
  unresolved parents, excluded events and omitted matches. Coverage is unknown.

Output:
  One JSON object. "type" is "thread" and "root" is the root ID.
  "events" holds signed events, including the root. "invalid" lists IDs with
  invalid ancestry. "unresolved" lists IDs with missing ancestors. "excluded"
  counts unrelated events and "omitted" counts matches beyond the limit.
  "coverage" is "unknown". Every row must verify, even when excluded.
  With --missing-parents, "missing_parents" lists the first absent ID on
  each unresolved path, sorted and deduplicated. An empty array means no
  known missing parent. This option never fetches events.

Examples:
  kili thread inspect --root root.json --events notes.jsonl --limit 20

Exit status:
  0: success. 2: invalid input. 1: output failure.
"#;
