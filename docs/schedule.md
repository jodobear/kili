# Offline schedule intent

Linux CLI, private issue #8 first delivery. Store one verified pre-signed event,
inspect it after restart, cancel it durably. Intent grants no execution permission.
No executor, daemon, relay contact, dispatch, retries, keys or signing.

```sh
mkdir -m 700 jobs
applecider-cli schedule create --job jobs/note --due 60 --expires 61 ws://127.0.0.1:17777/ < event.json
applecider-cli schedule show --job jobs/note
applecider-cli schedule cancel --job jobs/note
```

Supply each required option once. `create` requires explicit ASCII decimal u64
Unix seconds, `expires > due`. Leading zeroes accepted. Intended future execution
window is `due <= now < expires`; this delivery stores bounds only. Past windows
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
event content. Cancel remains idempotent; cancelled jobs retain original event and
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

State is bounded to 524288 bytes. Versioned six-element JSON array stores version,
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

Later delivery must define executor authorization, exclusive dispatch, fresh
cancellation/deadline checks, durable attempts, process death, mixed outcomes and
unknown/retry policy. None implemented or tested here.
