# Checks

Rust 1.100.1. Initial dependency cache: `cargo fetch --locked`.
Offline checks:

```sh
cargo fmt --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline --all-targets
cargo build --locked --offline
```

CI runs locked native checks. Set `CARGO_BUILD_JOBS=2` to cap compiler jobs.
Keep each checkout's `CARGO_TARGET_DIR` separate.

`tests/process.rs` starts real CLI processes and independent owned loopback
WebSocket peers. No public relay, nested Cargo build or external evaluator.
14 Linux cases cover immediate signed events, empty EOSE, dedup and ordering,
post-filter limits, forged/unmatched/undecodable events, separate clean and
timed-out sources, CLOSED/disconnect, validation before contact, help,
broken stdout, redirects and SIGINT cleanup. SIGINT case requires Unix `kill`;
non-Linux Unix runs eleven, other platforms ten. Peers observe socket teardown under deadlines.
Additional regressions check JSONL bytes and exact decoded signed events,
tags and CLOSED reasons with ESC, DEL, C1, literal backslashes and Unicode.
Linux cases reject raw invalid UTF-8 arguments without contact and exercise
/dev/full stderr alongside writable-stderr controls, clean/partial JSONL and
stdout failure. Configured stdio cases use spawn plus wait_with_output because
Tokio Command::output replaces stdout/stderr with pipes.
Child processes use kill-on-drop on failed checks. Finite command ignores stdin.

SDK replay runs committed process and binary test suites. Current pin first,
prior comparison revision second:

```sh
dev/check-sdk ../rustic-applesauce b2f71b8a948208599e9f2e0fbb74ab01863a9941
dev/check-sdk ../rustic-applesauce 59b78f4481d059bbb658b520f5ee93cf2a2bac59
```

Runner prints app and SDK SHAs, archives both commits into temporary dirs,
then changes only the archived SDK dependency and lock entry. Locked offline
`cargo pkgid` requires one unambiguous SDK at the archived path. `cargo tree`
checks the archived CLI root and its direct normal SDK dependency, including
version and path. Cargo applies `build.target` and `CARGO_BUILD_TARGET` as for
the suites. Cache dependencies for the selected target before offline replay.
Unused targets need no downloads. Each locked offline suite needs a
nonzero passing count. Failed or empty suites fail runner.
Current app pin and either checkout stay untouched. Each replay owns its target.
Runner uses Rust 1.100.1, two jobs and `$HOME/.cache/tmp`; cached deps required.
Temporary replay copies removed after completion. Save command output externally
when evidence must survive. Commit tests before replay, since runner uses HEAD.

No proof, performance, live-network, Windows or IPv6 runtime claim from Linux
loopback results. Parent review and integration remain separate.

## CLI and development relay

`dev/check-relay` uses Python 3 stdlib and explicit CLI/relay binaries. No builds,
public relays or added packages. Supply trusted binaries and SHA256 digests.
The supplied scenario must match `../applecider-dev-relay/scenarios/read.json`
with SHA256 `b36852edf50c34ddfdf91790034e11c2515e005ed107b0fa84e63db1d5420f5a`.
Runner checks all hashes before starting either binary. Example after building
both tools into their respective `target` directories:

```sh
export TMPDIR="$HOME/.cache/tmp" TMP="$HOME/.cache/tmp" TEMP="$HOME/.cache/tmp"
python3 dev/test-check-relay.py
CLI_BIN="$PWD/target/debug/applecider-cli"
RELAY_BIN="$(cd ../applecider-dev-relay && pwd)/target/debug/applecider-dev-relay"
dev/check-relay \
  --cli "$CLI_BIN" --cli-sha256 "$(sha256sum "$CLI_BIN" | cut -d ' ' -f1)" \
  --relay "$RELAY_BIN" --relay-sha256 "$(sha256sum "$RELAY_BIN" | cut -d ' ' -f1)" \
  --scenario "$PWD/../applecider-dev-relay/scenarios/read.json" \
  --out "$HOME/.cache/tmp/check-relay-run-1"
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
Development relay cannot script CLOSED; native process tests cover actual CLOSED.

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
padding is drained separately before JSONL parsing. Each SDK replay runs all of
`process`, `live_process`, `publish_process` and `verify_process`, with separate success/nonzero checks per suite.

Run `python3 dev/test-check-sdk.py` for eleven fake-Cargo replay controls: all
suites pass, each suite empty, each suite fails. Uses local archived commits;
no SDK build or network. Real downstream replay remains a separate check.
Diagnostics wait at most 50 ms per call; unread stderr cannot prevent process
exit. SDK lease-monitor and control tasks join before SDK/network teardown.
Blocked OS stdio work may remain until explicit process exit, as above.

`cargo test --locked --offline --bin applecider-cli retirement_` runs four
public-SDK retirement regressions. SDK clock callback gates apply after lease
check, before verification/report publication. Controller signals stop or reaches
initial deadline while apply is in flight. When concurrent execution permits,
controller forces retirement before releasing apply. Expected counts come from
signed valid/forged/duplicate frames and actual final store. Valid, invalid,
duplicate and timeout-boundary cases each fail under worker-spawn execution,
pass under shared LocalSet execution. No SDK internals or grace sleeps.

SDK replay also runs the CLI binary test target, with its own nonzero success
check, so SDK retirement regressions cannot be omitted from downstream evidence.
Fake-Cargo replay controls cover each suite's empty/failure case independently.

Noisy sibling regression sends verified duplicate frames while stdout stays full.
Silent source must time out and stop must retire live source before drain.
Final live source remains independently clean with duplicate count greater than
one, exact retained note and source sighting.


## Pre-signed publication

```sh
cargo test --locked --offline --test publish_process
python3 -B dev/test-check-publish.py
python3 -O -B dev/test-check-publish.py
python3 -B dev/test-check-sdk.py
```

Seven native publication process tests cover [command contract](publish.md).
Fixed signed fixture comes from `dev/publish.pinned.json`. Native tests use
owned loopback peers, verify exact outbound EVENT, distinguish malformed and
wrong-ID OK from a later correct ACK, preserve accepted/rejected text and
argument order, require unknown after silence/disconnect/cancellation, prove
HTTP 403 unsent, reject input before contact and check EOF gating/teardown.
Linux failing-output/stderr controls keep success/error exits separate.
SDK replay now gates `process`, `live_process`, `publish_process`, `verify_process` and binary
unit tests independently. Eleven fake-Cargo cases require nonempty success from
each suite and reject each suite's empty/failing result.

Frozen publication runner controls contain twelve groups, including partial
stdin delivery, short writes and write/flush/close errors. Existing
`dev/check-relay` owns supervision; no second supervisor. Controls run in native
CI without products or sockets. All expectations and fixture bytes stay fixed.

After building trusted CLI and relay binaries:

```sh
export TMPDIR="$HOME/.cache/tmp" TMP="$HOME/.cache/tmp" TEMP="$HOME/.cache/tmp"
CLI_BIN="$PWD/target/debug/applecider-cli"
RELAY_BIN="$(cd ../applecider-dev-relay && pwd)/target/debug/applecider-dev-relay"
python3 -B dev/check-publish \
  --cli "$CLI_BIN" --cli-sha256 "$(sha256sum "$CLI_BIN" | cut -d ' ' -f1)" \
  --relay "$RELAY_BIN" --relay-sha256 "$(sha256sum "$RELAY_BIN" | cut -d ' ' -f1)" \
  --out "$HOME/.cache/tmp/check-publish-run-1"
```

Use fresh output directory. Runner verifies binary and pinned fixture hashes
before startup. Twenty-one cases cover acceptance/rejection/lost reply/silence,
mixed destinations, HTTP rejection, input invalidity, total-input limits and
actual SDK EVENT sizes 65536/65537. Complete stdin write/flush/close required;
broken delivery fails even if child otherwise returns expected exit 2. This
proves parent delivery, not child consumption. Transcripts retain receipt/ACK
counts, exact argv and cleanup evidence. Existing deadlines: ready 4 seconds,
operation 700 ms, CLI 8 seconds, relay stop 3 seconds, output 1 MiB per stream.
Successful cleanup requires reaping and listener refusal. No external contacts.

Current SDK pin: `b2f71b8a948208599e9f2e0fbb74ab01863a9941`.
Adopts merged pooled-read driver fairness fix. CLI wire/pressure deadlines stay
unchanged. Independent review, downstream replay and joint integration checks
remain separate from local publication work.


## Offline verification

```sh
cargo test --locked --offline --test verify_process -- --test-threads=1
python3 -B dev/test-check-sdk.py
```

Frozen independent `tests/verify_process.rs` checks seven Linux process cases:
pretty/single/duplicate records, flush before next input, malformed/UTF-8 recovery,
every signed-field edit, strict fields/escaped duplicates, exact byte boundaries,
empty/usage and output failure. Fixture has valid 65527-byte object whose EVENT
frame would exceed publication limit. Offline verification accepts that object.
No signing, network or runtime binary override. Tests use Cargo-selected CLI.
SDK replay requires verify suite separately nonempty/successful; mocked controls
reject empty and failed verify suites. Existing finite/live/publish gates remain.

See [verify contract](verify.md) for byte/framing/error rules and public API map.
Acceptance adoption requires exact frozen fixture or reviewed correction; never
refresh expectations to accommodate implementation. Native checks, mutations and
shared-publication parser regressions remain required. Parent owns independent
review, downstream SDK archive replay and CI.

## Offline schedule intent

`cargo test --locked --offline --test schedule_process` runs twelve sealed process
cases plus native SIGINT regression, fixture control included. Exact event/policy across restart, idempotent
cancel, EOF gating, decimal/window/destination policy, input/wire bounds, strict
input, exclusive creation, private parent, invalid job and failed stdout.

`cargo test --locked --offline --test schedule_storage` runs ten Linux storage
regressions. Staged incomplete create/cancel, directory-inode locking against real
CLI contenders, corruption, forged/duplicate stored event, symlink/directory/socket/
FIFO state. Five-second process deadline exposes blocking special-file opens.
Staged interruption checks commit visibility, not actual power-loss behavior.
Path regressions cover show/cancel alias suffix rejection with target unchanged,
create no-replacement including dangling aliases, direct-path success, named-child
requirements and private direct-parent policy across dot/separator spellings.

SDK replay gates each schedule suite separately. Nineteen mocked Cargo cases
require nine nonempty successful suites and reject each suite empty/failure.
Run `python3 -B dev/test-check-sdk.py` after committing, runner archives HEAD.
Native full/fmt/strict Clippy/build and existing read/publication E2Es remain required.
Parent owns independent review and actual downstream replay.


## Foreground schedule run

Frozen independent `tests/schedule_run_process.rs`, SHA256
`1fc778395112e2c1db5c50f17b84219054aeb3b0182cf2ad67e50affe25725e2`,
owns 18 process cases. Accepted/rejected/unknown/unsent, exact signed EVENT and ACK,
wrong/malformed ACK, silent timeout, window/grant/destination refusals, contention,
SIGKILL after receipt, durable show, attempted cancel refusal, zero resends.
Positive protocol progress gates on receipt, never sleep.

`tests/schedule_run_controls.rs` adds four independent groups for malformed argv,
corrupt/nonprivate state, accepted-with-failed-stdout and SIGINT after receipt.
Binary schedule tests use compile-time-only hooks for due-1/due/expires-1/expires,
permission revocation before and after durable start, terminal-write failure, plus
actual SIGKILL before contact and after matching ACK. Fresh test processes execute
show and rerun against recovered unknown. No production hook argv/environment.
Ignored `crash_child` helper runs only through owning SIGKILL test.

```sh
cargo test --locked --offline --test schedule_run_process
cargo test --locked --offline --test schedule_run_controls
cargo test --locked --offline --bin applecider-cli schedule::
python3 -B dev/test-check-sdk.py
```

SDK replay independently gates both G2 suites alongside existing suites. Nineteen
fake-Cargo cases reject each of nine suites empty/failing, retain positive control.
Commit first; runner archives HEAD. Parent owns actual SDK replay, independent
review and CI. No power-loss, public-relay, Windows or performance claim.

G1 SIGINT control observes `/proc/PID/status` installed handler before signalling,
keeps valid input writer open through bounded exit assertion, requires exit 1,
static storage-failed row/diagnostic and absent job. Existing EOF case remains
positive control. Restricted environment may suppress signal delivery. Preserve
restricted failure; replay same binary/input natively with stdin held open and EOF
control before diagnosing signal code. Native result never waives required check.


## Ordered schedule destinations

Sealed additive `acceptance/g3.rs` runs through `schedule_run_process` alongside
all 18 frozen G2 cases. Original G1 remains 13 cases. G3 checks exact ordered
grants, eight peers, mixed continuation, HTTP denial, contention, SIGINT at both
indices, crash evidence, aggregate ACKs and failed output. Two guard controls
prove concurrent later-contact detection and normal release. Sealed source SHA256
`efa08be38e968f26691749d1ab608fae078c36d5d28293021ba76832b4c6d950`.

`cargo test --locked --offline --bin applecider-cli schedule::multi_tests` adds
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
controls remain. SDK replay continues gating same nine nonempty suites; new
transition and pressure tests belong to already selected binary/control suites.


## Shutdown-result and supervisor regressions

`cargo test --locked --offline --bin applecider-cli actual_shutdown_failure`
runs four independent cases: first/second peer, with/without latched stop.
Compile-time-only result seam changes actual `Publication.shutdown_ok` after
real matching ACK and clean owned transport. Production refusal gate then must
return `storage-failed`, preserve exact saved ACK/event/prefix, leave suffix
unstarted, reserve/contact nobody later and refuse restart. Existing checkpoint
controls remain; they establish checkpoint propagation only. They cannot replace
failed-publication-result coverage.

Delete only multi-path production `!result.shutdown_ok` refusal in disposable
source copy, retain every checkpoint. All four new cases must fail independently;
previous 24 unit cases passed against that deletion in independent review.
Original eight mutation claims split into seven production-risk kills plus one
hook-only kill. New actual-gate mutation supplies missing production coverage.
Mutation runs own initially empty targets; clear app artifacts before rebuilding
changed source/tests. Require fresh compilation and nonempty runtime failures.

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

CI retains original default native fmt/Clippy/test/build steps and permissions.
Adds normal/optimized SDK/G4 runner controls plus selected `dev/check-g4-suite`
gate, avoiding duplicate native execution there. Default native test concurrency
stays unchanged. Serial scheduling stays scoped to additive command.

SDK replay retains original nine resolution/nonzero suite gates, adds nonempty
serial `deferred_process`, then same protected default-image G4 gate inside
archived CLI/SDK pair. Commit first; replay archives HEAD. Each archive retains
its own sources/fixtures/output; shared owner independently owns fresh build
and image directories. Parent owns actual paired SDK replay and remote CI.

`python3 -B dev/test-check-sdk.py` and optimized `python3 -O -B` variant need no
adjacent SDK checkout. Strict inert Cargo/Git controls cover original scenarios,
archive resolution, artifact ownership/identity/layout, command failures, exact
G4 selection/results, private temp roots, caller sentinel preservation, native
empty/ignored-only rejection and legitimate ignored-helper success. Current
counts: 54 replay + 6 direct + 6 native scenarios, two unexpected-command probes.

Frozen `acceptance/g4.rs`, SHA256
`f6a64eb75d9a670bd954c7f19e9ab60eedb47d6843703159a7dc4f64ef11d93f`,
owns 47 cases. Fixtures copied byte-for-byte from reviewed independent acceptance.
Opt-in target requires `CLI_UNDER_TEST` and private `SCHEDULE_TEST_ROOT`; command
sets both. Run serially. Frozen closure oracle reconnects to recently released
ephemeral ports; parallel run produced listener-refusal failures. Cause remains
unconfirmed. Failed parallel run retained outside repo; no assertion changed. Independent standalone runner remains
separate from local command.

```sh
python3 -B dev/test-check-sdk.py
python3 -O -B dev/test-check-sdk.py
dev/check-g4
dev/check-g4-suite
cargo test --locked --offline --bin applecider-cli deferred:: -- --test-threads=1
cargo test --locked --offline --test deferred_process -- --test-threads=1
```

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


## Deadline completion and matrix follow-up

Signer deadline checked again when work returns. Controlled tests poll real
pipe/parser at deadline-minus-one, advance paused monotonic clock inside same
verified work poll, require timeout at deadline/after. Before-deadline control
succeeds. Owner recovery stays consumed/failed, event null, attempts empty,
repeat refused. No wall-time tolerance substitutes for these observations.

Claim and signed-save fault matrices now inspect complete fresh-process stdout
through EOF and exact diagnostics. Continuous accept guard spans owner refusal,
restoration and recovery. Queued accepts checked; listener closes and refuses.
Pre-rename claim faults retain scheduled eligibility: fresh wrong-ID grant refuses
without claim; explicit cancel succeeds. Consumed snapshots refuse run/cancel
without byte changes. Positive phase-order case retained.

Controlled stop covers partially blocked real request write, ready valid reply,
deadline/stop tie and stop becoming ready inside reply poll before publication.
Real CLI partial-request timeout uses trusted test-host exec with 4096-byte pipe,
legal unsigned draft, actual partial bytes, no appended terminal row, failed
consumed recovery and no repeat/contact. Test host launches CLI only.

Cleanup-owner fault cancels actual owned network task after operation retirement
and shutdown request, before join. Actual cancelled JoinError observed. Bounded
socket retirement and first/final peer refusal asserted. This is injected task
cancellation, not naturally reproduced transport close error or shutdown timeout.
Existing successful-result rewrite tests retain separate result-consumer scope.

Binary tests and `deferred_process` each coordinate child starts with an async
read/write lock. Concurrent starts hold shared leases through child output or
exit. Spawn return alone left a listener reachable in parallel tests.
Release each startup lease before requesting another lease. Both race
children reach their own barriers before either receives permission to run.
`guarded_output` bounds recovery startup and output together at three seconds.
Timeout drops the child with kill-on-drop enabled.

Deferred, multi-peer and integration tests watch for contact while waiting
for exclusive retirement. Under that lease, check each nonblocking socket
for queued connections, close it and require immediate refusal. Held-start
controls cover late contact and quiet retirement. Scoped probes check the
exclusive wait after job creation and before redispatch.

Signer tests check the dispatch result and injected stage before waiting for
host EOF. Lock refusal and claim failure can both return `storage-failed`.
Only the former leaves the injected writer in `Execution`. After virtual
protocol assertions, resume real time for the two-second pipe drain.

Final-peer-only window/permission mutants bypass index2 checks only; earlier
indices retain protection. Require explicit index2 refused contact. Signed-save
mutant from first handoff demonstrates missing separate signed-save phase.
Reservation commit still includes signed event; that mutant does not establish
contact before any durable signed event. Earlier evidence remains preserved.


Integration FD regression runs actual CLI help start and actual integration
listener retirement under scoped probes. Probes require owner reached while
correct lease held. Red stages distinguish bypassed start from bypassed
retirement; final concurrent and serial target retain every existing case.
Shared retained-listener control still detects deliberately open duplicate.
Separate deterministic inherited-FD probe retained unchanged outside repo.
No sleep, retry, whole-test serialization or production option added.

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

Initial red reached final peer, saved all accepted ACKs, incorrectly returned
success after permission revoke. Owner now revalidates private state after
successful outcome save/cleanup, including final peer. Cleanup/storage refusal
keeps precedence. Fresh show exact; fresh run/cancel already-attempted, bytes
unchanged. Suffix and recovery use continuous accept guards; queued accepts and
listener refusal checked. Checkpoint fault is controlled injection, not power-loss
or naturally observed fsync error.

```sh
cargo test --locked --offline --bin applecider-cli terminal_save_transitions_all_indices -- --test-threads=1 --nocapture
```

Remaining owner hook paths now explicitly retire their listeners. Reply/save
negative matrix keeps lifecycle guard through refusal, permission restoration,
fresh show/run/cancel; positive delivery permits only existing authorized phase,
then guarded recovery. Five actual SIGKILL phases retain signal9 and exact
recovery expectations; trailing stdout/stderr drained through bounded EOF before
fresh checks. Initial-executor race verifies complete remaining stdout, guarded
fresh recovery and listener retirement. Phase-order positive, direct backward
clock and parser-only helper also retire explicitly.

Test pipe reads/EOF drains have local two-second bounds; fresh child output has
existing three-second bound. Partial-request integration EOF drain also bounded.
These limits do not preempt synchronous filesystem calls or replace external
supervision. Parent owns external watchdog and abnormal child/process-group
cleanup for owner executables. No new supervisor or production timeout flag.
Retained executable paths/hashes, exact selections/counts/environment and separate
watchdog handoff live with local evidence; normal `dev/check-g4` remains an
in-process/local verification path, not proof of external abnormal retirement.

Controlled-time tests drive real descriptor readiness with bounded pending polls
at one fixed Instant. Kernel data/EOF does not guarantee Tokio's readiness cache
already observed it on first poll. Driver asserts clock unchanged while pending;
no timer-boundary tolerance or protocol retry. Verified finish hook still crosses
exact deadline inside one successful work poll. Initial default-concurrent
readiness failures retained separately; production deadline guard unchanged.
