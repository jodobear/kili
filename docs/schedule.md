# Scheduled publication

Linux foreground jobs. Store signed events or unsigned intents, then inspect,
cancel or execute explicitly. No daemon, automatic retry or resumed destination
suffix. CLI never holds keys, signs or launches a signer. Once consumed or
reserved, a job cannot be retried, cancelled or resumed, regardless of outcome.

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

| Condition | Action / boundary |
|---|---|
| Job location | Existing trusted private parent; parent, job and state deny group/other access |
| Unsafe path | Reject final-job/direct-parent symlinks, root, dot-only and `..`; redundant separators/dots cannot bypass checks |
| Busy job | `storage-failed`; inspect after owner exits. Never unlink locks, edit state or reuse paths |
| Invalid/missing state | Fail closed; preserve for inspection, no automatic repair |
| Interrupted create | May leave a reserved directory. Use a fresh path only after explicit operator decision |
| Failed write/output | Committed changes may remain; inspect `show`. Abandoned temp never replaces committed state |
| Trust | No defense against hostile same-UID writers, ancestor replacement, malicious storage or power loss; filesystem calls unbounded |

## One explicit foreground attempt

```sh
kili schedule run --job jobs/note --allow-id VERIFIED_ID --timeout-ms 3000 ws://127.0.0.1:17777/
```

Supply exact verified ID and every stored destination in canonical stored order.
Missing, incomplete, excess or duplicate destinations refuse; wrong identity/order refuses before contact.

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
consumes the job, including an unsent peer or unstarted suffix.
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
leaves unknown. Inspect with `show`; do not infer delivery from the process exit.

## Deferred signature through private host pipes

```text
kili schedule create --mode sign-later --job PATH --due UNIX_SECONDS --expires UNIX_SECONDS URL [URL ...]
```

Create accepts exactly `pubkey`, `created_at`, `kind`, `tags`, `content`, computes
expected ID and retains original values. Reject signed input, invalid encodings,
empty tags, duplicate/unknown fields and trailing JSON. Prospective EVENT must fit
65536 bytes. Creation stores no signing permission or signer endpoint.

Run sign-later through the [host integration](schedule-host.md). It supplies
independent authorization, the fresh correlation and private pipes; creating or
inspecting a job never supplies permission.

Show adds `mode`, `draft`, `event`, `signer`, `signer_error`, `attempts`. Event stays
null until signed save. Signer is `unrequested`, `unknown`, `failed` or `signed`;
failed signer carries a static error. State is `consumed` before reservation,
`attempted` thereafter. Sign-later run uses `attempts` even for one destination.
A consumed job cannot prompt again or dispatch its saved signature.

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

Late stop, expiry or policy change preserves saved ACK evidence but prevents
success or further dispatch. Cleanup failure takes precedence. For signer errors,
see [host protocol](schedule-host.md#pipe-protocol).
