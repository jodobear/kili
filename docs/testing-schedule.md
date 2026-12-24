# Scheduling regression contracts

Detailed invariants for scheduling test changes. Start with [checks](testing.md)
for commands and [schedule](schedule.md) for user behavior. These constraints
remain required; moving this reference does not remove tests or relax deadlines.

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
[runner controls](testing.md#sdk-replay) in both Python modes and runs `dev/check-g4-suite`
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

