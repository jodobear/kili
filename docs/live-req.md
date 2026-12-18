# Live req acceptance

`req --live` adds live reads. Finite req contract stays unchanged.
Same required author, kind 1, limit, timeout and canonical loopback peers.
Duplicate `--live` fails usage before contact. No retries or broader filters.
Current SDK pin: `b2f71b8a948208599e9f2e0fbb74ab01863a9941`.

## Public process contract

- Flushed JSONL `snapshot` records hold at most limit verified signed notes,
  newest first with ascending ID ties. Each replaces previous window.
  IDs deduplicate within window. Later windows may repeat IDs.
- Snapshot `revision` names SDK store revision. `coalesced:true` means revision
  skipped since previous snapshot. Snapshots are current state, never a complete
  event feed. Slow readers can miss intermediate states and older notes.
- Live snapshots have full signed `events`, without per-event source claims.
  Flushed `relay` records report each source independently. `terminal:false`
  EOSE keeps subscription open. Post-EOSE notes update window.
- Timeout bounds each source's initial EOSE wait, including setup. Events do not
  reset deadline. Silent source times out while siblings continue. CLOSED and
  transport failure retire only affected source. No implicit retry.
- Relay evidence includes verification, unmatched, undecodable and dropped counts,
  unknown coverage and conservative retention uncertainty past 8192 accepted
  frames across sources. Final clean requires observed EOSE and zero dirty counts.
  Malformed non-EVENT and unrelated subscription frames may be ignored by SDK.
- Store holds 8192 events. Window limit does not bound total traffic. SDK queues
  remain bounded. Coalescing and eviction never imply complete delivery.
- Stdin accepts exactly `stop\n` or EOF. Invalid input exits 1. Bounded parser
  rejects long input without retaining it. Ctrl-C exits 1. No stdin secret text
  reaches diagnostics. Stop/EOF exit 0 only when all source evidence clean and
  retention certain. Otherwise exit 1. Usage exits 2.
- Stop cancels live leases, joins store/network owners, then emits final snapshot,
  retained `event` records with exact SDK source sightings, terminal source records
  and `stopped` record. No active socket after process exit. Final records can be
  absent after broken/blocked stdout. Consumers require exit plus `stopped`.
- Output writes have 500 ms budget. Broken/blocked stdout exits 1 after cleanup.
  Every completed record flushes. Stderr best effort and control escaped.

## Independent executable expectations

Real CLI plus signed fixtures and deterministic loopback peers must establish:
post-EOSE note before stop; duplicate IDs in bounded sorted windows; exact final
sources; silent sibling initial timeout independent of live sibling; clean empty
EOF and stop; dirty forged/unmatched/undecodable plus valid control; CLOSED and
disconnect; stop before EOSE remains partial; invalid/long stdin; broken and blocked
stdout cleanup; SIGINT cleanup; canonical usage rejection before contact.
Peers check exact wire filters, count one REQ, observe CLOSE/socket teardown and
reject a second connection. Existing finite process suite and unchanged E.5
runner controls remain required. Linux loopback evidence only.

## Record details

Snapshots carry `type`, `revision`, `coalesced`, `coverage` and `events` array.
Relay updates carry finite report counts plus `terminal` and `eose`. `eose`
reflects latest SDK outcome, not durable history after subsequent failure.
`end` is `pending`, `eose`, `timeout`, `closed`, `failure` or `stopped`.
Intermediate `clean:true` describes evidence so far, never successful process
completion. Final `stopped` carries `reason`, `clean`, `coverage` and
`retention_uncertain`. Reasons are `stop`, `eof` or `sources-ended`.
Errors and SIGINT may end without `stopped`; exit remains 1.

Windows sample SDK state every 10 ms. Timers depend on runtime scheduling;
initial EOSE timeout is not strict process lifetime. Stop waits for current record
write, bounded by its 500 ms budget, before retiring owners.
SDK and network tasks join before return. Tokio stdio uses blocking tasks; an
idle stdin read or stalled output write can remain blocked until process exit.
CLI explicitly exits after driver cleanup. Abrupt external termination cannot
promise graceful protocol cleanup. Runtime evidence covers Linux only.

## Review regressions

Empty stdin EOF remains clean after EOSE. EOF after any nonempty prefix of
`stop\n` fails exit 1. Diagnostics have bounded best-effort delivery even when
stderr pipe stays full and unread. No input bytes enter diagnostics.

Each source owns an independent initial EOSE deadline, driven alongside SDK
report changes. Stdout backpressure, snapshot sampling and sibling work cannot
extend it. Deadline drops that source lease; late EOSE/events cannot restore
clean evidence or enter retained results. Timely EOSE disables initial deadline
and keeps lease live through blocked stdout. Stop retires leases independently
of output, while pending record must finish or fail before successful output.

SDK replay automatically runs `process`, `live_process`, `publish_process` and `verify_process`. Each suite must
succeed and report a nonzero passing count. Missing/empty suites fail closed.

## Report retirement ordering

Live store owner and lease monitors share one Tokio LocalSet thread. SDK apply
contains no await between lease check, store mutation and report publication.
Monitor report-read and lease drop also contain no await. These operations cannot
interleave across workers. Terminal reports include each completed apply,
including invalid and duplicate frame counts. In-flight work that began before
initial deadline can finish before timer runs; timers remain scheduling dependent.
Output waits and network work remain asynchronous. Each source still owns its
own deadline and stop control; no source waits for sibling completion to retire.
Finite reads retain their previous executor path. Finite/live reads share current SDK pin above.
