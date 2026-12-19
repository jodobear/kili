# Scheduled publication

Linux CLI, private issue #8 G1/G2. Store verified pre-signed event, inspect after
restart, cancel before attempt. Intent grants no execution permission. Explicit
foreground `run` authorizes one attempt at one stored destination. No daemon,
background executor, retries, keys or signing.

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

Every scored command emits one LF-terminated JSON object. Create/cancel success:

```json
{"type":"schedule","action":"create","state":"scheduled","id":"VERIFIED_ID","error":null}
{"type":"schedule","action":"cancel","state":"cancelled","id":"VERIFIED_ID","error":null}
```

Show success adds `due`, `expires`, `relays` and `event`. Only explicit show prints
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
Wrong ID/destination returns `permission-denied`, exit 2. Multi-destination stored
jobs return `invalid-policy`, exit 2, before partial dispatch. No ambient grant.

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
occurs immediately before starting one publication operation. No ongoing grant
revocation service exists. Later slices must define multi-destination execution,
explicit retry policy, sign-later mode and background ownership. SDK scheduling
coordination remains future shared-product work; G2 host adapter adds no SDK API.
