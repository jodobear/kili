# Scheduled publication

Linux CLI, G1/G2/G3/G4. Store a verified pre-signed event or an unsigned intent
with [`--mode sign-later`](#deferred-signature-through-private-host-pipes),
inspect after restart, cancel before execution claim or attempt. Intent grants no
execution permission. Explicit foreground `run` requires a fresh exact grant for
one ordered pass over all 1..=8 stored loopback destinations. Sign-later requires
independent host authorization and a verified signed response through private
pipes. The CLI never holds signing keys, signs or launches a signer. No daemon,
background executor, retries or resumed destination suffix.

The following create example uses the default pre-signed mode. See
[deferred signature](#deferred-signature-through-private-host-pipes) for unsigned
input and the host pipe protocol.

```sh
mkdir -m 700 jobs
applecider-cli schedule create --job jobs/note --due 60 --expires 61 ws://127.0.0.1:17777/ < event.json
applecider-cli schedule show --job jobs/note
applecider-cli schedule cancel --job jobs/note
```

Supply each required option once. `create` requires explicit ASCII decimal u64
Unix seconds, `expires > due`. Leading zeroes accepted. Intended future execution
window is `due <= now < expires`. Run checks current wall time. Past windows
remain inspectable. `show` and `cancel` accept only `--job PATH`.

Create consumes one complete event through EOF, including whitespace. Input and
SDK-encoded outbound EVENT each limited to 65536 bytes. Oversize input drains
through EOF. Shared publication parser requires exactly original seven fields,
rejects duplicate/escaped-duplicate, unknown, missing and trailing input. Public
`VerifiedEvent::try_from` verifies original event. Persist signed values exactly,
including Unicode, tag order, duplicates and empty values. JSON layout may change.
No cryptographic implementation or public SDK change.

Use publication's explicit destination policy: 1..=8 distinct canonical loopback
`ws://127.0.0.1:PORT/` or `ws://[::1]:PORT/` URLs, argument order preserved. Explicit
port required, including port 80, which canonicalizes away. No DNS, TLS,
credentials, non-root paths, queries, fragments, implicit relays or public IPs.

Legacy signed-mode commands emit one LF-terminated JSON object. Create/cancel success:

```json
{"type":"schedule","action":"create","state":"scheduled","id":"VERIFIED_ID","error":null}
{"type":"schedule","action":"cancel","state":"cancelled","id":"VERIFIED_ID","error":null}
```

Show success adds `due`, `expires`, `relays` and `event`. For legacy signed mode, only explicit show prints
event content. Cancel remains idempotent before attempt; cancelled jobs retain original event and
policy. Create never replaces an occupied path, even empty dirs or cancelled jobs.

Errors contain only `type`, `action`, static `error`. Exit 2 for
`invalid-arguments`, `invalid-policy`, `invalid-event`, `too-large`. Exit 1 for
`job-exists`, `job-missing`, `invalid-job`, `storage-failed`, I/O or interruption.
Unknown action reports `action: "unknown"`. Exit 0 requires successful commit or
inspection and completed stdout. Output has existing 500ms write budget;
diagnostics wait at most 50ms, never echo input or paths. Input has no deadline.
Non-Linux builds reject schedule usage; runtime verification covers Linux only.

## Storage and recovery

Caller supplies absent child path below existing caller-controlled private parent.
Group/other permission bits must be zero on parent, job dir and state file. Parent
and ancestors must stay under trusted caller control. Caller owns filesystem and
ownership policy. No defense claimed against hostile same-UID writers, ancestor
replacement, malicious storage or power loss. No recursive parent creation,
ambient queue, deletion or reuse command.

Job paths undergo lexical component cleanup once before storage operations.
Redundant separators and dot suffixes retain direct-directory behavior; they
cannot bypass final-job or direct-parent symlink rejection. No filesystem
canonicalization or symlink resolution. Root, dot-only paths and any `..`
component remain invalid. Trusted ancestor policy stays unchanged.

Create validates before exclusive directory reservation with mode 0700. Each job
directory inode owns nonblocking exclusive lock throughout state read/modify/write.
No lock file exists to unlink or recreate. Contender returns `storage-failed`;
caller may inspect again after owner exits. Kernel releases lock on process exit.

State bounded to 524288 bytes. G1 six-element JSON array stores version,
due, expires, ordered relays, explicit state and strict event JSON string. Array
envelope avoids duplicate member ambiguity; every read revalidates policy and
signed event. Missing, malformed, unknown-version or nonregular state fails closed.
Never edit state manually or infer missing state means scheduled.

Commit reserves fresh exclusive mode-0600 temp, writes all bytes, calls file
`sync_all`, renames to `state.json`, syncs job directory. Creation also syncs parent
before success. Cancel syncs directory and parent, including repeated cancel.
Sixteen bounded temp-name attempts never overwrite abandoned files or symlinks.
Directory locks remain stable across state rename. No hostile path-replacement
claim. Normal restart and staged interruption checks do not prove power-loss safety.

Interrupted creation may leave reserved dir or temp without committed state.
Show/cancel then return `invalid-job`; create returns `job-exists`. Keep failed job
for inspection, use fresh job path after explicit operator decision. No automatic
repair or execution. Interrupted cancel before rename retains old committed state;
after rename, fresh show sees cancelled state. Abandoned temp never overrides state.
Filesystem or output failure can follow rename. Inspect with show before deciding
next action; never blindly retry create. Invalid/corrupt jobs require operator
investigation, not default-state recovery. Permission or sync failure never grants
execution authority.

## One explicit foreground attempt

```sh
applecider-cli schedule run --job jobs/note --allow-id VERIFIED_ID --timeout-ms 3000 ws://127.0.0.1:17777/
```

Each option required exactly once. Timeout ASCII decimal 1..=60000 ms. URL uses
publication policy and must canonicalize to sole stored URL. Grant ID must match
verified event ID exactly. Missing grant/URL returns `invalid-arguments`, exit 2.
Wrong ID/destination returns `permission-denied`, exit 2. Multiple destinations
require complete ordered grant below. No ambient grant.

Under nonblocking exclusive directory lock, run revalidates stored event, state,
permissions and current wall clock. Before due returns `not-due`; at/after expiry
returns `expired`; cancelled returns `cancelled`. Each exits 1 without contact or
state change. No waiting for due, grace window or timestamp rewrite.

Before starting network driver, run durably commits attempted state with outcome
`unknown`, message null. G2 uses version 2, same six fields plus seventh element
`[outcome,message]`. Untouched G1 schema unchanged. After sync, run rechecks private
parent/job/state, directory identities, exact state and time before contact.
Expiry/revocation during sync refuses contact; conservative unknown remains.
One directory lock spans selection, durable start, publication and terminal commit.
Show/cancel/run contenders return `storage-failed` immediately.

Publication reuses public pooled `publish_with_timeout` owner. Exact signed EVENT,
matching ACK, publication limits, cancellation, deadlines and bounded teardown
remain shared with `publish`. HTTP 403 before admission proves `unsent`; lost ACK,
silent peer or cancellation yields `unknown`. Accepted/rejected ACK text preserved
exactly. No outcome permits another attempt, including unsent.

Run writes exactly one JSONL row after durable terminal commit and cleanup:

```json
{"type":"schedule","action":"run","state":"attempted","id":"VERIFIED_ID","relay":"EXACT_CANONICAL_URL","outcome":"accepted","message":"ACK_TEXT","error":null}
```

Exit 0 requires acceptance, persistence, output and cleanup. Other outcomes or
operational failure exit 1. Show retains original signed fields/policy, changes
state to `attempted`, adds only `attempt`:

```json
{"attempt":{"relay":"EXACT_CANONICAL_URL","outcome":"unknown","message":null}}
```

Rerun returns `already-attempted`, exit 1. Cancel also returns `already-attempted`,
exit 1, preserving evidence. Neither action repairs or replaces prior outcome.
Crash before contact or after ACK but before result commit leaves unknown after
restart. Fresh exact grant cannot resend. Terminal temp-write failure leaves prior
unknown; failures after rename may expose terminal state. Output failure can follow
successful persistence. Inspect with show; never infer failure means safe retry.

Trust scope remains caller-controlled private filesystem. No hostile same-UID,
ancestor replacement, power-loss or cross-platform guarantee. Authorization check
occurs immediately before starting each publication operation. No ongoing grant
revocation service exists. Explicit retries, background ownership
and shared SDK scheduling remain future work. Host adapter adds no SDK API.


## Ordered multiple destinations

For 2..=8 stored destinations, supply every canonical URL in stored order:

```sh
applecider-cli schedule run --job jobs/note --allow-id VERIFIED_ID --timeout-ms 3000 ws://127.0.0.1:17777/ ws://127.0.0.1:17778/
```

Exact verified ID and fresh complete grant required. Missing subset, excess or
canonical duplicates return `invalid-policy`, exit 2. Wrong ID, order or peer
returns `permission-denied`, exit 2. Initial refusals leave intent unchanged,
contact nobody. Single-peer output and G1/G2 limits remain unchanged.

One nonblocking exclusive directory owner spans entire pass through final commit
and cleanup. Peers run sequentially. Before every reservation and again after
sync before contact, check stop, clock within `[due,expires)`, directory identities,
private permissions, original verified event and exact grant. Each reservation
commits current `unknown` plus unreserved `unstarted` suffix. Each result commits
before next peer can reserve or contact. Ordinary rejected, unknown and unsent
outcomes continue through already authorized pass. No outcome authorizes retry.

Completed pass emits exactly one JSONL object:

```json
{"type":"schedule","action":"run","state":"attempted","id":"VERIFIED_ID","attempts":[{"relay":"CANONICAL_URL","outcome":"accepted","message":"ACK_TEXT"}],"error":null}
```

Array includes every stored destination in order. Exact matching ACK supplies
accepted/rejected and original message, including empty strings and controls.
Other messages null. Fresh show retains original G1 fields and adds identical
`attempts`, never singular `attempt`. Exit 0 requires every acceptance, durable
results, completed output and clean shutdown. Other completed outcomes exit 1.

Operational abort stops entire pass. Writable stdout receives only static
`type`, `action`, `error` object; inspect show for authoritative partial evidence.
SIGINT returns `interrupted`, exit 1, retires current operation immediately and
stops suffix. Matching ACK observed before stop may remain accepted/rejected;
otherwise reserved unknown unless unsent proven. Signal owner spans transitions.
Expiry/backward-before-due returns `expired`/`not-due`, exit 1. Clock, persistence
or cleanup failure returns `storage-failed`, exit 1. Private directory recheck
returns `invalid-policy`, exit 2. Invalid state returns `invalid-job`, exit 1.
Persistence/cleanup failure takes precedence over interruption. Stop prevents
renewed dispatch. Active permission/window change cannot unsend bytes; current
bounded attempt drains, saves only through trusted storage, then stops suffix.

Version 3 state extends original six-element envelope with ordered
`[[outcome,message],...]`. Only attempted multi state permits 4 MiB storage bound;
G1/G2 remain at 524288 bytes. Output also stays below 4 MiB without truncation.
Conservative bound: eight ACK messages each decode to at most 65536 bytes;
JSON/control encoding costs at most six bytes per decoded byte, totaling
3145728 bytes. Original EVENT encoding at most 65536 bytes; nested state string
costs at most twice that, 131072 bytes. Show event/control encoding costs at most
393216 bytes. Canonical loopback URLs, u64 times, fixed fields and envelopes add
less than 4096 bytes. State stays below 3280896; show below 3543040, including
newline. Input over ceiling fails closed, including otherwise valid JSON followed
by whitespace. Per-frame and original-event caps unchanged.

Any durable reservation makes run/cancel return `already-attempted`, exit 1,
including unknown, unsent and unstarted suffix. No repair, continuation or reset.
Before rename failure retains previous complete snapshot. Uncertain directory
sync after rename may expose complete pre/post snapshot only. Crash after ACK
before result save leaves unknown. Output failure preserves commits. Each peer
gets its own timeout plus existing two-second transport shutdown; output budget
500 ms, diagnostics 50 ms. No filesystem-call real-time guarantee or power-loss
claim. Linux owned-loopback verification only.

See the [independent foreground host example](schedule-host.md) for caller-owned
authorization and process restart checks.

## Deferred signature through private host pipes

G4 adds explicit `--mode sign-later` to `create` and `run`. Existing signed-job
commands retain their rows and behavior. `show` and `cancel` detect stored mode.

```text
schedule create --mode sign-later --job PATH --due UNIX_SECONDS --expires UNIX_SECONDS URL [URL ...]
schedule run --mode sign-later --job PATH --allow-id ID --allow-pubkey PUBKEY --correlation HEX64 --signer-stdio --signer-timeout-ms MS --timeout-ms MS URL [URL ...]
```

Create consumes exactly `pubkey`, `created_at`, `kind`, `tags`, `content` through
EOF. Reject missing/unknown/duplicate fields, signed objects, invalid encodings,
empty tags and trailing input. Input and prospective SDK EVENT each <=65536 bytes.
Existing rust-nostr computes expected ID. Preserve original timestamp, text and
tag order. No signing authority, correlation or endpoint stored at creation.

Fresh run requires expected ID/key, complete ordered destinations and fresh
64-character lowercase-hex correlation. Each timeout is ASCII decimal 1..=60000ms.
Host must independently authorize intent and destinations. Copying stored values
into argv establishes no independent permission check.

Host supplies two exclusive private per-child pipes, initially empty. CLI checks
pipe type/access; regular files, sockets and terminals refuse before claim.
Pipe checks cannot establish anonymous origin, freshness or exclusive peer
identity. Host owns those preconditions and closes unrelated inherited copies.
Nonblocking registration affects duplicated descriptors sharing their open-file
description. Reserve these endpoints for this exchange.

CLI durably consumes execution claim before writing any request byte. Under same
nonblocking directory lock, it rechecks current paths, permissions, exact state,
grant, stop and wall window after claim sync. Refusal retains consumed claim,
unknown signer and empty attempts. No second prompt after failure or crash.

Stdout first emits one LF-terminated request with exactly these fields:

```json
{"type":"sign-request","version":1,"correlation":"HEX64","mode":"sign-later","id":"ID","pubkey":"PUBKEY","draft":{"pubkey":"PUBKEY","created_at":1700000000,"kind":1,"tags":[],"content":"text"},"due":0,"expires":18446744073709551615,"relays":["ws://127.0.0.1:17777/"]}
```

Host first validates full request, current permission and actual signer
availability. It then supplies one response on stdin, closes input and keeps
draining stdout until CLI exits. Supported responses:

```json
{"type":"sign-response","version":1,"correlation":"HEX64","status":"signed","event":{"id":"ID","pubkey":"PUBKEY","created_at":1700000000,"kind":1,"tags":[],"content":"text","sig":"SIG"}}
{"type":"sign-response","version":1,"correlation":"HEX64","status":"denied"}
{"type":"sign-response","version":1,"correlation":"HEX64","status":"unavailable"}
```

Response requires LF after complete object, then optional JSON whitespace through
EOF. Unknown, duplicate and escaped-duplicate members refuse. Invalid complete
frames terminate without waiting for EOF. Valid response cannot dispatch before
EOF. Request/reply caps each 131072 encoded wire bytes, including LF and trailing
whitespace. Escaped equivalents can exceed cap. First excess byte terminates.
One monotonic signer deadline covers request write, reply read and EOF. Deadline
wins ready-response tie. Finish-time check also rejects parsing/verification
that crosses deadline during same work poll. Partial/failed request output suppresses terminal stdout
record, preserving static stderr and durable evidence for fresh `show`.

SDK verifies supplied signed event. All five original values, key and ID must
match frozen intent. Successful reply is host's current permission/availability
attestation. Correlation is not cryptographic authentication; event signature
proves no current key possession. Fixture replay tests verification and IPC only.
CLI launches no signer. Host owns signer cancellation/reaping; timeout or lost
reply cannot establish external signing stopped.

After valid reply, recheck current policy/window/stop, persist exact signed event,
then recheck after sync. Only then enter existing ordered G3 reservation/send/save
owner. One signature across all destinations. Driver/contact cannot precede
verified reply and signed persistence. Per-peer unknown reservation precedes
contact. Operational failure stops suffix; ordinary mixed outcomes continue.
Cleanup/storage failure outranks stop. No retry, resumed suffix or saved-signature
dispatch on fresh invocation.

New-mode success rows add `mode: "sign-later"`. Show always includes `draft`,
`event`, `signer`, `signer_error`, `attempts` alongside ID/window/destinations.
`event` stays null until signed result saved. Signer states: `unrequested` before
claim; `unknown` after interrupted claim; `failed` after durable signer failure;
`signed` with exact saved event. `signer_error` holds static failure code only for
failed signer. Show state is `consumed` before reservation, `attempted` thereafter.
Run success uses ordered G3 attempts array even for single destination.

Denied reply returns exit2/`permission-denied`; unavailable or empty EOF returns
exit1/`signer-unavailable`; signer deadline returns exit1/`signer-timeout`;
invalid reply returns exit2/`invalid-signer-response`. Pending SIGINT records
exit1/`interrupted`; SIGKILL recovers consumed/unknown. Any consumed job refuses
run/cancel with exit1/`already-consumed`. No attempts fabricated before reservation.
Failed terminal output preserves committed signed event/outcomes.

G4 storage uses separate versioned array, unsigned intent plus computed ID,
optional exact signed event, signer evidence and optional ordered attempts.
No placeholder signature persisted. Existing storage caps/atomic commits apply.
Every read revalidates draft and any signed event. No power-loss, hostile
same-UID/ancestor race, filesystem real-time or cross-platform guarantee.
Specific hardware/NIP-46/extension signer integration remains untested.

Successful per-peer outcome save can cross stop, expiry or permission revoke.
Saved accepted ACK remains evidence. Owner checks private state after successful
save and cleanup, including final destination, before reporting success. Late
stop/expiry/policy refusal stops unstarted suffix; fresh invocation still refuses
attempted/consumed job. Cleanup failure retains precedence over stop.
