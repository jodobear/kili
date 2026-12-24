# Checks

Rust 1.100.1. Initial dependency cache: `cargo fetch --locked`.
Offline checks:

```sh
cargo fmt --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline --all-targets
cargo build --locked --offline
```

Run focused checks locally and record revisions and results in the PR
for independent review. [CI](../.github/workflows/ci.yml) selects Guidance only
for regular prose edits to root AGENTS.md under trusted base rules. Guidance
checks references without executing contributor commands. Mixed edits, examples,
unknown input and missing planner output require the full
[checks](../.github/workflows/checks.yml). Native, fresh G4 and gate controls remain
separate. Require the complete CI result on the PR head before merging.
Master reuses only the latest complete passing PR attempt with the same tested
merge tree, base, head and job inventory. Dependency, workflow and CI-tooling
changes always run in full on PR and master, as do release candidates.

The CI helpers in dev/shared are generated from an immutable Applecider tooling
revision, independent of the SDK pin. Offline drift and adapter controls:

```sh
python3 -IB dev/shared/pin.py
python3 -B dev/test-passed-pr.py
python3 -OB dev/test-passed-pr.py
```

Use a reviewed Applecider checkout's dev/export-shared with the full tooling
revision and this checkout's root to update or roll back. Repeat with --check
for independent source comparison. Commit generated files together. Preserve
local edits before recovering from a refused update. CI uses committed copies
without fetching tooling or requiring a sibling checkout.

Set `CARGO_BUILD_JOBS=2` to cap compiler jobs.
Keep each checkout's `CARGO_TARGET_DIR` separate.

## Product checks

Run the full native suite before delivery. For a focused change:

| Area | Command |
|---|---|
| Finite reads and help examples | `cargo test --locked --offline --test process` |
| Offline identifiers, drafts and threads | `cargo test --locked --offline --test offline_process` |
| Live reads | `cargo test --locked --offline --test live_process` |
| Saved live reads | `cargo test --locked --offline --test checkpoint_process` |
| Verification | `cargo test --locked --offline --test verify_process` |
| Publication | `cargo test --locked --offline --test publish_process` |
| Schedule create, show and cancel | `cargo test --locked --offline --test schedule_process --test schedule_storage` |
| Scheduled execution | `cargo test --locked --offline --test schedule_run_process --test schedule_run_controls` |
| Deferred signing | `cargo test --locked --offline --test deferred_process` |
| Internal schedule controls | `cargo test --locked --offline --bin kili schedule::` |
| Internal signer controls | `cargo test --locked --offline --bin kili deferred::` |
| Independent host policy | `CLI_UNDER_TEST="$PWD/target/debug/kili" python3 -B dev/test-schedule-host.py` |
| Frozen acceptance | `dev/check-g4-suite` |

Use the Cargo-selected binary for native process tests. The host gate requires a
prior build and also runs signer lifecycle and Unicode signing controls. It
refuses optimized Python because its assertions are required.

These tests use owned loopback peers, disposable state and fixed public signed
fixtures. No production keys, public relays or external signing service required.
Linux-only cases use signals, private Unix paths and failing pipes. Check platform
cfgs before interpreting an absent case as coverage.

## Test maintenance

- Define expected wire messages, exits and persisted state independently of the
  implementation. Never refresh frozen expectations merely to make tests pass.
- Preserve authorization checks at each destination, exact signed event and
  ordered grants across restart. A consumed job or uncertain send cannot be retried
  by restarting, regranting permission or changing the clock.
- Separate rejection, lost ACK, storage failure and cleanup failure. Keep valid
  partial read results; EOSE never proves complete history. Check current filters
  after checkpoint restore; cached sightings never grant fresh network demand.
- Preserve existing deadlines. Forced cleanup must not turn a timeout into success.
  Observe protocol progress with receipts or barriers, not sleeps. Reap owned
  children, join workers and drain output before asserting listener refusal.
  Resource errors or a timeout leave closure unknown. Never signal a reaped PID.
- Keep descriptor leases around process startup and listener retirement. In
  fixed-time signer tests, acquire the exclusive lease before creating pipes;
  close the reply writer before releasing it. Do not launch children or wait for
  another lease while holding it. Inherited writers can prevent EOF.
- Drive deadline boundaries through the real parser and pipe adapter. Kernel EOF
  does not prove Tokio cached readiness. Resume real time before bounded drains.
  Preserve original request/read/EOF deadline and reject a reply tied with expiry.
- Exercise crash recovery in fresh processes. Filesystem fault injection does not
  establish power-loss safety; task cancellation does not prove a natural transport
  shutdown failure. Keep those claims separate.
- Keep ignored crash helpers under their owning tests. A filtered command can exit
  successfully with zero tests; require named successes and a nonzero pass count.
- Keep mutations in disposable copies with separate targets. Confirm the intended
  assertion rejects the mutation, not an unrelated setup failure. Independent
  review and actual SDK replay remain required.

## Frozen G4

`dev/check-g4-suite` builds a fresh default CLI, selects its Cargo JSON artifact,
copies it into a private directory and verifies its hash before and after tests.
It requires exactly 47 listed and passing cases, with none failed, ignored,
measured or filtered. Caller build artifacts remain untouched.

`dev/check-g4` runs the full native suite serially before the same G4 gate. CI
runs native separately, so it uses `dev/check-g4-suite`. Do not substitute
prebuilt binaries, relax the frozen oracle or add production fault flags.

Temporary state belongs under `$HOME/.cache/tmp`; create that directory first.
Use a fresh private job root. The runner supplies `CLI_UNDER_TEST` and
`SCHEDULE_TEST_ROOT`, retires owned children and rejects changed binaries or
leftover jobs. Pipe drains have two-second bounds; guarded fresh child checks
have three-second bounds. These do not preempt synchronous filesystem calls.
Abnormal process-group cleanup requires separate external supervision.

Historical listener-refusal and timing failures remain unattributed. Preserve
failed attempts separately from later passes. Loopback results do not establish
public-network, Windows, IPv6, power-loss or performance guarantees.

## SDK replay

Use reviewed code only: replay executes consumer code with access to local
sources. Keep revisions, argv, environment and full suite results privately.
Record failed attempts separately; a retry never erases a failure.

Commit CLI changes first. The [runner](../dev/check-sdk) archives CLI HEAD and a
local SDK commit. Set `SDK_CANDIDATE` to the reviewed SDK's full SHA. Run the
pin first, then the candidate.

```sh
dev/check-sdk ../rustic-applesauce 22872545f7f987000586c97e7a74effe40296c75
dev/check-sdk ../rustic-applesauce "$SDK_CANDIDATE"
```

| Requirement | Check |
|---|---|
| Source | Committed CLI HEAD and exact local SDK commit; archives only |
| Dependency | Preserve pin shape and features; change only archived SDK dependency/lock entry |
| Features | Enabled `nip19` requires actual archive identities, direct normal SDK edge and shared bech32 dependency |
| Receipt | `SDK_NIP19` retains full Cargo resolve; paired replay compares graphs and lock |
| Cache | Fetch crates for selected Cargo target before offline replay |
| Isolation | Rust 1.100.1, two jobs, separate temporary target under `$HOME/.cache/tmp` |
| Results | Stable unique `SDK_SUITE` names, same test names/outcomes per pair, nonzero passes per suite |
| Gates | All normal suites and fresh default-image G4; mock controls cannot prove compatibility |

Temporary archives are removed on exit. Preserve output before cleanup.

Run [mock controls](../dev/test-check-sdk.py) separately. No SDK checkout,
build or network required.

```sh
python3 -B dev/test-check-sdk.py
python3 -O -B dev/test-check-sdk.py
```

CI runs both control modes separately from native and G4. Empty, failed or
ignored-only suites refuse; ignored helpers may accompany passing tests.

## CLI and scripted relay

Use `--embedded` to run both roles in separate processes from the same
verified binary. The HTTP rejection control still uses its own helper.

```sh
CLI_BIN="$PWD/target/debug/kili"
CLI_SHA=$(sha256sum "$CLI_BIN" | cut -d ' ' -f1)
work=$(mktemp -d "$HOME/.cache/tmp/embedded.XXXXXXXX")
dev/check-relay --cli "$CLI_BIN" --cli-sha256 "$CLI_SHA" --embedded \
  --scenario "$PWD/relay/scenarios/read.json" --out "$work/read"
dev/check-publish --cli "$CLI_BIN" --cli-sha256 "$CLI_SHA" --embedded \
  --out "$work/publish"
```

To check another relay binary, replace `--embedded` with
`--relay PATH --relay-sha256 SHA`. Both modes use the same checks.

Use trusted prebuilt binaries and SHA256 digests. The runner checks identities
before launch. Use the committed `relay/scenarios/read.json`, not an edited copy.
Python 3 standard library only; no builds or public contacts.

```sh
export TMPDIR="$HOME/.cache/tmp" TMP="$HOME/.cache/tmp" TEMP="$HOME/.cache/tmp"
python3 -B dev/test-check-relay.py
python3 -B dev/test-check-publish.py
```

| Requirement | Value |
|---|---|
| Output | New directory below `$HOME/.cache/tmp`; transcripts, argv, exits, cleanup and `summary.json` retained |
| Focused case | `--case interrupted`; clean control `--case empty` |
| Ready / CLI exit / relay stop | 4 s / 8 s / 3 s |
| Stream cap | 1 MiB per stdout/stderr stream |
| Success | Exact signed fields, sources and relay outcomes; relay exit 0, children reaped and listener refuses connection |
| Failure | Deadline/output limit remains failed even if cleanup succeeds |

Scripted relay cannot emit CLOSED; native process tests cover it. These runners
establish owned IPv4 loopback handoff, not public-network or cross-platform behavior.
