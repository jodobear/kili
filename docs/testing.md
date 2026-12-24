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

`tests/process.rs` starts real CLI processes and independent owned loopback
WebSocket peers. No public relay, nested Cargo build or external evaluator.
Linux cases cover immediate signed events, empty EOSE, dedup and ordering,
post-filter limits, forged/unmatched/undecodable events, separate clean and
timed-out sources, CLOSED/disconnect, validation before contact, help,
broken stdout, redirects and SIGINT cleanup. SIGINT case requires Unix `kill`.
Platform cfgs select supported cases.
Peers observe socket teardown under deadlines.
Additional regressions check JSONL bytes and exact decoded signed events,
tags and CLOSED reasons with ESC, DEL, C1, literal backslashes and Unicode.
Linux cases reject raw invalid UTF-8 arguments without contact and exercise
/dev/full stderr alongside writable-stderr controls, clean/partial JSONL and
stdout failure. Configured stdio cases use spawn plus wait_with_output because
Tokio Command::output replaces stdout/stderr with pipes.
Child processes use kill-on-drop on failed checks. Finite command ignores stdin.

The process target also runs `help::` regressions. Scoped help must finish with
stdin held open, keep stderr empty, preserve malformed-usage refusal and fail on
unwritable stdout. Independent checks require command-specific limits and
uncertainty/authorization guidance. The main-help first line intentionally changed
to a command index; finite request bounds and compatibility guidance remain in
`req --help`.

On Linux, every command-help example runs as its literal shell command against
the Cargo-selected binary. Private fixture files supply signed events and host
approval. Owned peers check filters, exact outbound events, ACKs and teardown.
Cases include offline single/JSONL verification, finite reads, two live processes
saving/restoring fresh checkpoints, publication, and schedule create/show/cancel/run.
The restored live example receives no new event. Its retained event must come
from the first process's checkpoint. A second contact after each example fails.
No public relay or signing service is used. SDK replay selects the process target,
so these checks also run against the archived SDK.

## SDK replay

Each Rust suite emits `SDK_SUITE NAME` before its test output. Keep names unique and stable across SDK revisions. Preserve the full log, including ignored tests. Applecider's paired replay compares test names and outcomes within each suite. Record retries and any manual correction separately from the final passing attempt. For measured tasks, use the [shared closeout procedure](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#tool-checks-and-task-measurements) with project `kili`. Keep records private.

Commit CLI changes first. The [runner](../dev/check-sdk) archives CLI HEAD and a
local SDK commit. Set `SDK_CANDIDATE` to the reviewed SDK's full SHA. Run the
pin first, then the candidate.

```sh
dev/check-sdk ../rustic-applesauce 22872545f7f987000586c97e7a74effe40296c75
dev/check-sdk ../rustic-applesauce "$SDK_CANDIDATE"
```

The runner also accepts the exact pinned dependency shape with
`features = ["nip19"]` and preserves it during archive path substitution. The
default shape stays featureless and emits no feature receipt. Tooling support
alone does not enable the feature in the application.

For the enabled shape, locked offline Cargo metadata must identify the actual
Kili and SDK archives, a direct normal SDK edge, SDK features exactly `["nip19"]`,
and the same unique normal bech32 dependency for both packages. After validation,
`SDK_NIP19` carries Cargo's complete unchanged `resolve` object, including every
node, feature, dependency kind and target. SDK pairing owns full comparison of
both graphs and the committed lock. A receipt alone never passes replay: all
normal suites, identities and G4 remain required. Run controls in ordinary and
optimized Python modes.

Use reviewed code only. Replay can access private sources. Save the command,
printed revisions, environment and suite output privately before discarding logs.
Mock controls and prebuilt relay checks cannot establish SDK compatibility.

Replay changes only the archived dependency and lock entry. Locked offline
`cargo pkgid` requires one SDK at the archived path. `cargo tree` checks the CLI
root and direct normal SDK dependency, including version and path. Cache crates
for Cargo's selected target (`build.target` or `CARGO_BUILD_TARGET`). Unused
targets need no downloads.

Each run uses Rust 1.100.1, two jobs and a separate target under
`$HOME/.cache/tmp`. Temporary copies disappear on exit. Each suite needs a
nonzero passing count. The runner selects suites, including relay library, serve process and binary tests,
serial deferred-process tests and protected default-image G4 acceptance.
Use command output for current counts.

Run [mock controls](../dev/test-check-sdk.py) separately. No SDK checkout,
build or network required.

```sh
python3 -B dev/test-check-sdk.py
python3 -O -B dev/test-check-sdk.py
```

[CI](../.github/workflows/checks.yml) runs both variants separately from native
checks and G4. Fake Cargo and Git reject unexpected commands. Controls cover
archive selection, command failures, artifact identity and layout, private temp
roots, caller sentinel preservation and exact G4 results. Empty, failed and
ignored-only suites must fail. Ignored helpers may accompany passing tests.

Linux loopback results establish no proof, performance, public-network, Windows
or IPv6 claim. Parent review and integration remain separate.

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

`dev/check-relay` checks trusted prebuilt CLI/relay handoff on owned IPv4 loopback
peers. Uses Python 3 stdlib and explicit CLI/relay binaries. No builds,
public relays or added packages. Supply trusted binaries and SHA256 digests.
The `ordered_reads` scenario must match `relay/scenarios/read.json`
with SHA256 `0fd30e130d2042691961a9f240eec6feab5ab70922eea06b91a2b26921925851`.
Runner checks all hashes before starting either binary. Run the controls separately.

```sh
export TMPDIR="$HOME/.cache/tmp" TMP="$HOME/.cache/tmp" TEMP="$HOME/.cache/tmp"
python3 -B dev/test-check-relay.py
python3 -B dev/test-check-publish.py
```

Use a new output directory for each run. Output must live below
`$HOME/.cache/tmp`. Runner preserves process transcripts, argv, exit/cleanup
status and `summary.json`. Stdout prints deterministic case summaries without
ports, PIDs or timings. Add `--case interrupted` for focused disconnect replay;
`--case empty` checks its nearest clean control. Full run includes exact ready
URL handoff unchanged, repeated signed duplicates reduced to one event,
cross-source duplicates, clean plus silent source with partial results,
disconnect retaining its event and empty EOSE. Signed event fields and source
lists must match exactly. Disconnect requires `failure`, never `closed`.
The scripted relay cannot send CLOSED; native process tests cover actual CLOSED.

Ready deadline is 4 seconds, CLI exit deadline 8 seconds, relay stop deadline
3 seconds. Each stdout/stderr stream has a 1 MiB cap. Failed deadlines/output
limits fail the case; cleanup still terminates and reaps children. Successful
cleanup requires relay exit 0 and listener refusal after stop. Oracle controls
reject wrong terminals, missing/changed events, missing reports, false clean
results, wrong exits and unsafe URLs. Synthetic controls also check unchanged
ready URL argv, output overflow and forced cleanup. These checks establish Linux
loopback handoff only. They do not establish public-relay or cross-platform behavior.

## Live req

`cargo test --locked --offline --test live_process` checks live CLI process
acceptance from [live contract](live-req.md). Signed post-EOSE windows, dedup,
ordering, source sightings, independent timeout, dirty frames, CLOSED/disconnect,
EOF/stop, invalid stdin, unsafe arguments and broken/blocked stdout. Each peer
checks wire filters, observes teardown, rejects reconnect. Linux pipe cases use
closed and unread pipes. SIGINT and 8193 accepted duplicates check shutdown
and conservative retention uncertainty. Finite suite and E.5 runner remain unchanged.

Review regressions additionally cover all truncated stop prefixes, full unread
stderr with invalid stdin and failed stdout, timely/late EOSE while stdout pipe
is prefilled, plus normal-drain controls. Linux pipe sizes come from F_GETPIPE_SZ;
padding is drained separately before JSONL parsing.

Diagnostics wait at most 50 ms per call; unread stderr cannot prevent process
exit. SDK lease-monitor and control tasks join before SDK/network teardown.
Blocked OS stdio work may remain until explicit process exit, as above.

`cargo test --locked --offline --bin kili retirement_` runs four
public-SDK retirement regressions. SDK clock callback gates apply after lease
check, before verification/report publication. Controller signals stop or reaches
initial deadline while apply is in flight. When concurrent execution permits,
controller forces retirement before releasing apply. Expected counts come from
signed valid/forged/duplicate frames and actual final store. Valid, invalid,
duplicate and timeout-boundary cases each fail under worker-spawn execution,
pass under shared LocalSet execution. No SDK internals or grace sleeps.

[SDK replay](#sdk-replay) includes binary retirement regressions.

Noisy sibling regression sends verified duplicate frames while stdout stays full.
Silent source must time out and stop must retire live source before drain.
Final live source remains independently clean with duplicate count greater than
one, exact retained note and source sighting.

The duplicate-budget case retains its 20-second deadline and 8193-event boundary.
On timeout it reports the last accepted count, next target, peer send
progress, child PID, loopback endpoint and last row class before retiring its
owned peer and child. Counts are sampled progress evidence, not an attribution
of the stalled component. No retry or deadline extension follows a failure.
The compact withheld-batch control signals after the second permit, observes 32
accepted events and no second batch, then checks structured progress and the same
child/peer cleanup path without waiting for the wall-time deadline.
The original complete-delivery case remains the positive control.


## Pre-signed publication

```sh
cargo test --locked --offline --test publish_process
python3 -B dev/test-check-publish.py
python3 -O -B dev/test-check-publish.py
```

Native publication process tests cover [command contract](publish.md).
The `publication` scenario uses the signed event from `dev/publish.pinned.json`. Native tests use
owned loopback peers, verify exact outbound EVENT, distinguish malformed and
wrong-ID OK from a later correct ACK, preserve accepted/rejected text and
argument order, require unknown after silence/disconnect/cancellation, prove
HTTP 403 unsent, reject input before contact and check EOF gating/teardown.
Linux failing-output/stderr controls keep success/error exits separate.
Use [SDK replay](#sdk-replay) for downstream execution and mocked runner checks.

Publication runner controls cover partial
stdin delivery, short writes and write/flush/close errors. Existing
`dev/check-relay` owns supervision; no second supervisor. Controls run in native
CI without products or sockets. Keep signed event bytes and expected outcomes fixed.

Run the [embedded publication check](#cli-and-scripted-relay) with a fresh
output directory. Runner verifies binary and pinned fixture hashes
before startup. Cases cover acceptance/rejection/lost reply/silence,
mixed destinations, HTTP rejection, input invalidity, total-input limits and
actual SDK EVENT sizes 65536/65537. Complete stdin write/flush/close required;
broken delivery fails even if child otherwise returns expected exit 2. This
proves parent delivery, not child consumption. Transcripts retain receipt/ACK
counts, exact argv and cleanup evidence. Existing deadlines: ready 4 seconds,
operation 700 ms, CLI 8 seconds, relay stop 3 seconds, output 1 MiB per stream.
Successful cleanup requires reaping and listener refusal. No external contacts.

SDK pin: `22872545f7f987000586c97e7a74effe40296c75`.
Use downstream replay before adopting another SDK revision.


## Offline verification

```sh
cargo test --locked --offline --test verify_process -- --test-threads=1
```

Independent `tests/verify_process.rs` checks Linux process cases:
pretty/single/duplicate records, flush before next input, malformed/UTF-8 recovery,
every signed-field edit, strict fields/escaped duplicates, exact byte boundaries,
empty/usage and output failure. Fixture has valid 65527-byte object whose EVENT
frame would exceed publication limit. Offline verification accepts that object.
No signing, network or runtime binary override. Tests use Cargo-selected CLI.
Use [SDK replay](#sdk-replay) for downstream suite gates and mocked rejection checks.

See [verify contract](verify.md) for byte/framing/error rules and public API map.
Acceptance adoption requires exact frozen fixture or reviewed correction; never
refresh expectations to accommodate implementation. Native checks, mutations and
shared-publication parser regressions remain required. Parent owns independent
review, downstream SDK archive replay and CI.

## Offline schedule intent

`cargo test --locked --offline --test schedule_process` runs sealed process
cases plus native SIGINT regression, fixture control included. Exact event/policy across restart, idempotent
cancel, EOF gating, decimal/window/destination policy, input/wire bounds, strict
input, exclusive creation, private parent, invalid job and failed stdout.

`cargo test --locked --offline --test schedule_storage` runs Linux storage
regressions. Staged incomplete create/cancel, directory-inode locking against real
CLI contenders, corruption, forged/duplicate stored event, symlink/directory/socket/
FIFO state. Five-second process deadline exposes blocking special-file opens.
Staged interruption checks commit visibility, not actual power-loss behavior.
Path regressions cover show/cancel alias suffix rejection with target unchanged,
create no-replacement including dangling aliases, direct-path success, named-child
requirements and private direct-parent policy across dot/separator spellings.

Use [SDK replay](#sdk-replay) for committed schedule suites and mocked rejection checks.
Native full/fmt/strict Clippy/build and existing read/publication E2Es remain required.
Parent owns independent review and actual downstream replay.


## Foreground schedule run

Original G2 `tests/schedule_run_process.rs` at
`606c306eb608aef7c274923130418b6a42593d8e` has SHA256
`1fc778395112e2c1db5c50f17b84219054aeb3b0182cf2ad67e50affe25725e2`.
The current harness adds G3 and selects `CARGO_BIN_EXE_kili`. G2 covers
accepted/rejected/unknown/unsent, exact signed EVENT and ACK,
wrong/malformed ACK, silent timeout, window/grant/destination refusals, contention,
SIGKILL after receipt, durable show, attempted cancel refusal, zero resends.
Positive protocol progress gates on receipt, never sleep.

`tests/schedule_run_controls.rs` adds independent groups for malformed argv,
corrupt/nonprivate state, accepted-with-failed-stdout and SIGINT after receipt.
Binary schedule tests use compile-time-only hooks for due-1/due/expires-1/expires,
permission revocation before and after durable start, terminal-write failure, plus
actual SIGKILL before contact and after matching ACK. Fresh test processes execute
show and rerun against recovered unknown. No production hook argv/environment.
Ignored `crash_child` helper runs only through owning SIGKILL test.

```sh
cargo test --locked --offline --test schedule_run_process
cargo test --locked --offline --test schedule_run_controls
cargo test --locked --offline --bin kili schedule::
```

Use [SDK replay](#sdk-replay) for both G2 suites. Parent owns actual SDK replay,
independent review and CI. No power-loss, public-relay, Windows or performance claim.

G1 SIGINT control observes `/proc/PID/status` installed handler before signalling,
keeps valid input writer open through bounded exit assertion, requires exit 1,
static storage-failed row/diagnostic and absent job. Existing EOF case remains
positive control. Restricted environment may suppress signal delivery. Preserve
restricted failure; replay same binary/input natively with stdin held open and EOF
control before diagnosing signal code. Native result never waives required check.


## Ordered schedule destinations

Sealed additive `acceptance/g3.rs` runs through `schedule_run_process` alongside
frozen G2 cases. G3 checks exact ordered
grants, eight peers, mixed continuation, HTTP denial, contention, SIGINT at both
indices, crash evidence, aggregate ACKs and failed output. Two guard controls
prove concurrent later-contact detection and normal release. Sealed source SHA256
`efa08be38e968f26691749d1ab608fae078c36d5d28293021ba76832b4c6d950`.

`cargo test --locked --offline --bin kili schedule::multi_tests` adds
compile-time-only clock/stop/checkpoint tests at both indices. Reservation and
terminal commit write/file-sync/rename/directory-sync faults preserve complete
snapshots. Clock edges/failure, permissions, identity/content/grant changes,
previous-save barrier, held owner, stop transitions, ACK race, cleanup failure,
active revocation/expiry and dirty ACK timeout check saved prefix/unstarted tail.
Owned SIGKILL children stop after durable reservation and observed ACK; fresh
process show precedes refused run/cancel. Ignored helper runs only under owner.
No production test flags or environment bypass.

Independent valid-state size check pads valid multi state with trailing JSON
whitespace to exact 4 MiB, then one byte over. Below-limit control must load;
oversized must fail. Size-check mutation must fail this assertion. Existing
all-whitespace corrupt-state case remains sealed and unchanged.

`schedule_run_controls` additionally fills owned Unix socket stdout before real
CLI run. Two accepted results must persist despite bounded failed output; fresh
show and refused restart prove no rollback/retry. Existing /dev/full and all G2
controls remain. New transition and pressure tests belong to binary/control
suites selected by [SDK replay](#sdk-replay).


## Shutdown-result and supervisor regressions

`cargo test --locked --offline --bin kili actual_shutdown_failure`
runs four independent cases: first/second peer, with/without latched stop.
Compile-time-only result seam changes actual `Publication.shutdown_ok` after
real matching ACK and clean owned transport. Production refusal gate then must
return `storage-failed`, preserve exact saved ACK/event/prefix, leave suffix
unstarted, reserve/contact nobody later and refuse restart. Existing checkpoint
controls remain; they establish checkpoint propagation only. They cannot replace
failed-publication-result coverage.

For mutation checks, delete the multi-path production `!result.shutdown_ok`
refusal in a disposable copy while retaining checkpoints. Each
`actual_shutdown_failure` case must fail at runtime. Use separate targets and
require fresh application compilation. Checkpoint controls alone cannot establish
coverage of the actual publication result.

`python3 -B dev/test-check-relay.py` and `python3 -O -B dev/test-check-relay.py`
retain interrupted `Thread.start` with non-null identity and independent retire,
join and stream-close errors. Fault probes mock child creation, signals, sockets
and native thread startup; no real signals during injected startup faults.
Partial thread startup controls cover relay, read CLI and publication CLI.
Production operation waits stay eight seconds; join deadline remains two seconds.
Cleanup must reap child, join every started thread and attempt every stream close
while preserving each independent error. Repeat publication controls normally and
with `-O`; run fresh trusted publication/read handoffs through corrected supervisors.

Schedule help regression checks `URL [URL ...]` and complete ordered grant wording,
plus unchanged create/show/cancel syntax. Original G1/G2 process assertions remain.

## Deferred-signature checks

| Check | Command |
| --- | --- |
| Full native suite plus sealed G4 | `dev/check-g4` |
| Signer interruption and restart, including `g4_sigint_during_signer_wait_consumes_without_attempt` and `g4_contention_kill_recovery_no_repeat` | `dev/check-g4-suite` |
| Owner checkpoints, including `owner_actual_sigkill_claim_reply_signed_recovery_no_repeat` | `cargo test --locked --offline --bin kili deferred:: -- --test-threads=1` |
| Process pipes, output and listener cleanup | `cargo test --locked --offline --test deferred_process -- --test-threads=1` |

Check for the named test's `... ok` line. Filtering `deferred_process` by a
[sealed G4](../acceptance/g4.rs) name can exit successfully with zero tests.

`dev/check-g4-suite` owns fresh default CLI build and protected private copy.
It selects exactly one fresh non-test binary from Cargo JSON, follows returned
nested target layout, rejects missing/stale/outside artifacts, logs image hash.
Caller target artifacts stay untouched. Owner creates `$HOME/.cache/tmp`, exports
TMPDIR/TMP/TEMP, uses own fresh target, mode-0700 CLI directory and empty private
job root. Selected copy hash checked before tests and after each test command.

`dev/check-g4` delegates to same owner with `--native`: full default-feature
all-target native suite serially, then one exact 47-case G4 run serially. Native
success requires positive pass count; ignored crash helpers remain allowed.
Empty native or ignored-only native result refuses before G4. G4 listing runs no
cases; require 47 unique listed names, identical passed names, exact summary with
zero failed/ignored/measured/filtered. Changed copy or leftover jobs reject.

CI keeps the default native checks and concurrency. It runs the
[runner controls](#sdk-replay) in both Python modes and runs `dev/check-g4-suite`
in its own job to avoid repeating native tests. SDK replay runs G4 inside each
archived CLI/SDK pair. Each run isolates sources, fixtures, output, build and
image directories. The integrator owns paired replay and records its results.

Frozen `acceptance/g4.rs`, SHA256
`0addde4bf2da8dae3e2b61ab465d9d101ce6974e164a63454ee99146379c9cf4`,
owns 47 cases. The rename changes only the expected diagnostic prefix and
line wrapping. Signed fixtures and case selection stay unchanged.
Opt-in target requires `CLI_UNDER_TEST` and private `SCHEDULE_TEST_ROOT`; command
sets both. Run serially. Frozen closure oracle reconnects to recently released
ephemeral ports; parallel listener-refusal failures remain unresolved. Preserve sealed
assertions. Independent standalone runner remains separate from local command.

Binary tests exercise real owner with compile-time-only pipe, clock, stop,
checkpoint and supplied-grant revision hooks. Claim/signed-result commit faults
cover write/file-sync/rename/directory-sync. Post-claim stop, clock/window,
parent/job/state permissions/identities, frozen intent and ID/key/destination grant
changes must emit zero request bytes, no reservation/contact. Fresh processes
show consumed/unknown, refuse run/cancel. Positive owner observes durable signed
snapshot separately before first reservation.

Controlled Tokio time polls real pipe adapter before/at deadline. Tests witness
actual partial request bytes with measured backpressure, keep same deadline
through write/read/EOF, reject ready-response tie, missing LF/EOF and partial
frames. Invalid first frame remains terminal while host pipe stays open.
Actual input/SDK EVENT byte limits and text encodings have direct regressions.

Owned child tests SIGKILL after claim, reply, signed save, reservation and matching
ACK before outcome save. Fresh-process recovery preserves consumed or attempted
unknown evidence and refuses repeats. Two actual executors gate immediately
before real lock, release together, hold winner at request and require exactly
one prompt plus nonblocking loser. Both release orders and controlled expiry
while waiting covered. Ignored child helper runs only through owning tests.

Default-native `deferred_process` checks broken request pipe and broken/blocked
terminal output after real EVENT/ACK, bounded exits, saved outcomes, refused
restarts and owned listener closure. Existing G3 barrier loops now include final
peer; actual failed shutdown-result tests add final-peer cases with/without stop.
No product fault flags, new signing or host signer launch.

Mutation evidence must distinguish exact row failures, forbidden request/contact,
combined decision bypasses and hook sensitivity. Simple event-comparator deletion
still encounters independent grant refusal; combined binding bypass tests actual
forbidden contact. Separate signed-save/order and post-sync permission/window
bypasses require runtime kills. Independent adjudication remains mandatory; local
nonzero result alone grants no equivalence waiver or completion verdict.


## Signer deadline, persistence and cleanup controls

Controlled-time tests drive the real pipe/parser at one fixed Instant, including
deadline-minus-one, deadline and after. A finish hook crosses the deadline within
one successful work poll. Assert unchanged clock while bounded readiness polls
remain pending. Kernel data and EOF alone do not imply cached Tokio readiness.
For fixed-time reply tests, acquire the exclusive descriptor lease before
creating pipes and starting timers. Close the reply writer before releasing
the lease. A child forked while the writer is open can delay EOF until exec.
Never launch a child or wait for another lease while holding this one.
Require timeout at/after deadline and success before it. Recovery stays
consumed/failed with null event, empty attempts and refused repeat.

Claim and signed-save matrices check complete fresh-process output through EOF,
exact diagnostics and continuous contact guards through refusal and recovery.
Pre-rename claim faults retain scheduled eligibility; consumed snapshots refuse
run/cancel without changed bytes. Positive phase-order control remains required.
Final-peer window/permission mutations must retain earlier-index checks and
require explicit final-peer refused contact. Deleting signed-save alone leaves
the reservation commit's signed event; it cannot establish contact before any
durable signed event.

Stop controls cover blocked request write, ready valid reply, deadline tie and
stop becoming ready within reply poll. Partial-request integration uses actual
pipe backpressure and bytes; require bounded exit, no appended terminal row,
failed consumed recovery, no repeat/contact. Cleanup injection cancels the actual
owned task before join and observes JoinError. It establishes injected task
cancellation, not a natural transport-close error or shutdown timeout. Keep
successful-result rewrite tests separate.

Binary and integration starts hold shared FD leases through child output/exit.
Release startup before another lease request. Race children must both reach
barriers before either runs. Retirement watches for late contact while waiting
for exclusive lease, checks kernel backlog, closes listeners and requires
`ConnectionRefused`. A timeout or resource error leaves closure unknown. A successful
connection can also mean another listener reused the port.

Signer tests inspect dispatch result/injected stage before host EOF and resume
real time before bounded drain. Lock refusal leaves injected writer in
`Execution`, unlike claim failure with the same `storage-failed` result.

Shared FD helpers live in `src/process_test.rs`. Their regressions run
once through the binary's `src/process_test_tests.rs`; `deferred_process` uses
the same helpers without repeating those tests. Both targets retain caller
wiring probes for actual startup and listener retirement. Integration controls
also cover queued contact and stalled-input child reaping. No sleep, retry,
whole-test serialization or production option substitutes for these checks.

```sh
cargo test --locked --offline --test deferred_process
cargo test --locked --offline --test deferred_process -- --test-threads=1
```

## Successful terminal-save transitions

`terminal_save_transitions_all_indices` defines independent persisted outcomes
from frozen contract and G3 rules. Twelve rows, indices0/1/2 crossed with unchanged,
stop, expiry and job-permission revoke. First change occurs inside successful
`PeerCommit(index, true, DirectorySync)`, after rename and before actual directory
sync. No earlier change or injected commit error. Accepted prefix/active ACK stays
saved; suffix unstarted. Stop returns interrupted, expiry expired, private-policy
revoke invalid-policy. Unchanged control completes all three accepted.

Owner revalidates private state after
successful outcome save/cleanup, including final peer. Cleanup/storage refusal
keeps precedence. Fresh show exact; fresh run/cancel already-attempted, bytes
unchanged. Suffix and recovery use continuous accept guards; queued accepts and
listener refusal checked. Checkpoint fault is controlled injection, not power-loss
or naturally observed fsync error.

```sh
cargo test --locked --offline --bin kili terminal_save_transitions_all_indices -- --test-threads=1 --nocapture
```

Owner hook paths retire listeners across refusal, permission restoration and
fresh recovery. SIGKILL cases retain signal9 and exact recovered state. Drain
trailing stdout/stderr through bounded EOF before fresh checks. Race, phase-order,
backward-clock and parser controls also retire their owned listeners.

Pipe reads/EOF drains have two-second bounds; guarded fresh child startup/output
has three-second bound and kill-on-drop. These limits do not preempt synchronous
filesystem calls. `dev/check-g4` verifies locally in-process; external watchdog
and abnormal process-group cleanup need separate evidence. No new supervisor,
production timeout flag or cross-platform claim.

## Independent host authorization

After building the trusted CLI, run `CLI_UNDER_TEST="$PWD/target/debug/kili" python3 -B dev/test-schedule-host.py`.
The [host guide](schedule-host.md) describes independent policy, reload cutoffs and
restart/contact-count acceptance. CI runs this check after the native build.

## Live checkpoint restart acceptance

`cargo test --locked --offline --test checkpoint_process` runs actual Unix CLI
processes against owned loopback peers. It checks save/restart, current filters,
historical sightings versus fresh counts, no demand to a cached relay, malformed/
missing/oversize/nonprivate/symlink input, existing output/staging paths, late save
collision and mandatory fresh arguments. Committed SDK replay includes this target with independent nonempty/failure
controls. Existing finite, live, host and G4 gates remain required. Checkpoint save errors must stay distinct from successful stop.

The schedule-host gate also runs `dev/test-unicode-signing.py`. Fixed public
signatures cover 21800 and 22000 copies of é through external callback and
one-shot publication, exact peer receipts and refused restart. No keys or new
dependencies. An oversized serialized request must fail before process launch.

Offline help regression coverage includes `id` and `draft` with stdin held open,
invalid extra arguments and failed stdout. Literal examples compare exact JSON,
including identifier format and every unsigned draft field.
`checkpoint_kind0_versions_restart_with_distinct_sightings` uses three CLI
processes and separate loopback sources. It retains two metadata versions across
restart with their original sightings, exact current filters and no old contacts.
Test-only listener allocation shares retirement exclusion. Unexpected contacts
report local and remote endpoints; teardown still requires connection refusal.
This prevents local allocation during a retirement probe, without attributing
historical scheduling failures to port reuse or changing their deadlines.
