# Scheduled publication

Linux foreground jobs. Store signed events or unsigned intents, then inspect,
cancel or execute explicitly. No daemon, automatic retry or resumed destination
suffix. CLI never holds keys, signs or launches a signer.

```sh
mkdir -m 700 jobs
kili schedule create --job jobs/note --due 60 --expires 61 ws://127.0.0.1:17777/ < event.json
kili schedule show --job jobs/note
kili schedule cancel --job jobs/note
```

## Create and inspect

| Input | Rule |
|---|---|
| `--job` | Absent child below an existing trusted private parent; never replaces an occupied path |
| `--due`, `--expires` | Required once, ASCII decimal u64 Unix seconds; expires > due |
| Execution window | due <= now < expires; no waiting or grace period |
| Destinations | 1 to 8 distinct ordered `ws://127.0.0.1:PORT/` or `ws://[::1]:PORT/` URLs |
| URLs | Explicit port; no DNS, TLS, credentials, path, query, fragment or public address |
| Signed input | One event through EOF; original seven fields exactly once, no unknown/duplicate fields or trailing JSON |
| Limits | Input and encoded EVENT each 65536 bytes; oversize input drains to EOF |

Creation verifies signatures and preserves signed values and tag order.
`show` and `cancel` accept only `--job`. Cancel is idempotent before execution;
cancelled jobs retain event and policy. Past windows remain inspectable.

```json
{"type":"schedule","action":"create","state":"scheduled","id":"VERIFIED_ID","error":null}
{"type":"schedule","action":"cancel","state":"cancelled","id":"VERIFIED_ID","error":null}
```

Show adds `due`, `expires`, `relays` and `event`. Only explicit show prints signed
content. Errors contain `type`, `action`, static `error`; never input or paths.

## Storage and recovery

- Parent, job directory and state must deny group/other access. Caller controls
  ancestors and filesystem. Reject final-job/direct-parent symlinks, root,
  dot-only and `..` paths. Redundant separators/dots do not bypass checks.
- Nonblocking directory lock spans execution. Contenders return `storage-failed`;
  inspect after owner exits. Do not edit state, unlink locks or reuse a job path.
- Missing, malformed, nonregular or unknown-version state fails closed. Commits
  use exclusive private temp files, file sync, rename and directory sync.
- Interrupted create may leave reserved directory without valid state. Preserve
  it for inspection; choose a fresh path only after explicit operator decision.
  No automatic repair. An abandoned temp file never overrides committed state.
- Failure after rename can leave committed changes. Inspect with show before
  deciding what happened. Output failure does not undo persistence.
- No guarantee against hostile same-UID writers, ancestor replacement, malicious
  storage or power loss. Filesystem calls have no real-time bound.

## One explicit foreground attempt

```sh
kili schedule run --job jobs/note --allow-id VERIFIED_ID --timeout-ms 3000 ws://127.0.0.1:17777/
```

Supply exact verified ID and every stored destination in canonical stored order.
Permission comes from the caller, never the saved job. Missing/subset/excess or
duplicate destinations refuse; wrong identity/order refuses before contact.

| Stage | Durable behavior |
|---|---|
| Before due, expired or cancelled | Refuse without contact or state change |
| Reservation | Save `unknown` before contact; unreserved suffix stays `unstarted` |
| Each destination | Recheck grant, time, private paths/identities, exact event and stop before reservation and after sync |
| Matching ACK | Save accepted/rejected and exact message before next destination |
| Lost ACK, silence or cancellation | Unknown unless unsent is proven |
| HTTP 403 before admission | Unsent |
| Operational failure | Stop suffix; inspect durable evidence |

Peers execute sequentially. Ordinary rejected/unknown/unsent results continue the
already-authorized pass, but never permit another attempt. Any durable reservation
makes fresh run/cancel refuse, including an unsent peer or unstarted suffix.
Revocation cannot unsend bytes; the bounded active operation drains, then suffix
stops. Persistence/cleanup failure takes precedence over interruption.

Single-destination run result:

```json
{"type":"schedule","action":"run","state":"attempted","id":"VERIFIED_ID","relay":"EXACT_CANONICAL_URL","outcome":"accepted","message":"ACK_TEXT","error":null}
```

Show adds singular `attempt` for a signed single-destination job. Multi-destination
run/show use ordered `attempts`, one entry per stored destination:

```json
{"type":"schedule","action":"run","state":"attempted","id":"VERIFIED_ID","attempts":[{"relay":"CANONICAL_URL","outcome":"accepted","message":"ACK_TEXT"}],"error":null}
```

Other messages are null. Operational abort emits only a static error; show holds
partial evidence. SIGINT stops renewed dispatch. Crash after ACK but before save
leaves unknown. Restart or a fresh grant cannot retry or resume.

## Deferred signature through private host pipes

```text
schedule create --mode sign-later --job PATH --due UNIX_SECONDS --expires UNIX_SECONDS URL [URL ...]
schedule run --mode sign-later --job PATH --allow-id ID --allow-pubkey PUBKEY --correlation HEX64 --signer-stdio --signer-timeout-ms MS --timeout-ms MS URL [URL ...]
```

Create accepts exactly `pubkey`, `created_at`, `kind`, `tags`, `content`, computes
expected ID and retains original values. Reject signed input, invalid encodings,
empty tags, duplicate/unknown fields and trailing JSON. Prospective EVENT must fit
65536 bytes. Creation stores no signing permission or signer endpoint.

Host independently approves intent, key, window and ordered destinations. Supply
fresh 64-character lowercase-hex correlation and two exclusive, initially empty,
private per-child pipes. Files, sockets and terminals refuse before claim. Host
owns pipe freshness, peer identity and unrelated inherited descriptor closure;
CLI pipe checks cannot establish these. Nonblocking flags affect shared descriptors.

CLI durably consumes the job before emitting any request byte:

```json
{"type":"sign-request","version":1,"correlation":"HEX64","mode":"sign-later","id":"ID","pubkey":"PUBKEY","draft":{"pubkey":"PUBKEY","created_at":1700000000,"kind":1,"tags":[],"content":"text"},"due":0,"expires":18446744073709551615,"relays":["ws://127.0.0.1:17777/"]}
```

Host checks full request, current permission and signer availability. Return one
response, close stdin, then drain stdout through process exit:

```json
{"type":"sign-response","version":1,"correlation":"HEX64","status":"signed","event":{"id":"ID","pubkey":"PUBKEY","created_at":1700000000,"kind":1,"tags":[],"content":"text","sig":"SIG"}}
{"type":"sign-response","version":1,"correlation":"HEX64","status":"denied"}
{"type":"sign-response","version":1,"correlation":"HEX64","status":"unavailable"}
```

| Exchange rule | Requirement |
|---|---|
| Framing | Complete JSON + LF, optional JSON whitespace, then EOF |
| Strictness | Reject unknown/duplicate/escaped-duplicate members; invalid complete frames stop immediately |
| Size | Request/reply each 131072 encoded UTF-8 bytes, including LF/whitespace |
| Deadline | One monotonic budget covers request write, reply read, EOF and verification; expiry wins ties |
| Binding | Verify signature, expected ID/key and all five frozen draft values |
| Release | No dispatch before EOF, verified reply and durable signed save; recheck policy/window/stop after sync |

Partial request-output failure suppresses terminal stdout; inspect fresh show.
Correlation is not authentication. A valid signature proves neither current key
possession nor that external signing stopped. Host owns signer cancellation and
reaping. See [host integration](schedule-host.md) for independent authority.

Show adds `mode`, `draft`, `event`, `signer`, `signer_error`, `attempts`. Event stays
null until signed save. Signer is `unrequested`, `unknown`, `failed` or `signed`;
failed signer carries a static error. State is `consumed` before reservation,
`attempted` thereafter. Sign-later run uses `attempts` even for one destination.
No consumed job can prompt again, cancel, retry or dispatch a saved signature.

## Limits and exits

| Limit | Value |
|---|---|
| Run / signer timeout | 1 to 60000 ms each |
| State | 524288 bytes ordinarily; state with ordered attempts up to 4 MiB, including one-destination sign-later |
| Output | 4 MiB ceiling, no truncation; write budget 500 ms |
| Diagnostics | Best effort, 50 ms |
| Input | No deadline |
| Per-peer shutdown | Up to 2 s after its operation budget |

| Exit | Cases |
|---|---|
| 0 | Successful create/show/cancel; run requires every acceptance, persistence, output and clean shutdown |
| 2 | Invalid arguments/policy/event, too large, permission denied, invalid signer response |
| 1 | Storage/I/O, missing/existing/corrupt job, not due/expired/cancelled, interrupted, already attempted/consumed, nonaccepted run |

Denied signer reply is exit 2/`permission-denied`; unavailable or empty EOF is
exit 1/`signer-unavailable`; deadline is exit 1/`signer-timeout`. Late stop, expiry
or permission change after saved ACK preserves that evidence but prevents success
or further dispatch. Cleanup failure retains precedence. No hardware/NIP-46 signer,
public-network or cross-platform guarantee.
