# Live reads

```sh
kili req --live --author "$AUTHOR" --kind 1 --limit 20 \
  --timeout-ms 1000 ws://127.0.0.1:7777/
```

Uses the [finite request inputs](finite-reads.md#inputs), but only numeric loopback
relays. Public-read grants are refused. No retries or broader filters.

## Input and shutdown

| Input | Result |
|---|---|
| `stop\n` or empty EOF | Retire owners, then emit final records |
| Any other input, including partial `stop` at EOF | Exit 1; never echo input |
| Ctrl-C | Cleanup, exit 1; final records not guaranteed |
| Duplicate `--live` or invalid arguments | Exit 2 before contact |

Each source has its own initial EOSE timeout, including setup. Events, sibling
work and stdout backpressure do not reset it. EOSE keeps the subscription live;
CLOSED, failure or initial timeout retires only that source. Late events cannot
restore a timed-out source. Timers depend on runtime scheduling; timeout is not
a process-lifetime bound.

## JSONL records

| Record | Fields / meaning |
|---|---|
| `snapshot` | `revision`, `coalesced`, `coverage`, `events`; replaces previous window |
| `relay` | [Finite evidence fields](finite-reads.md#results), plus `terminal` and `eose` |
| Final `event` | Retained signed event and exact-ID SDK source sightings |
| `stopped` | `reason`: `stop`, `eof` or `sources-ended`; `clean`, `coverage`, `retention_uncertain` |

- Windows hold at most the requested limit, newest first then ascending ID.
  IDs deduplicate within a window but may recur in later snapshots.
- `coalesced:true` means revisions were skipped. Snapshots are sampled state,
  not a complete event stream. Coverage stays unknown.
- Kind 0 is retained history: two metadata versions may appear for one author.
  It is not the current-profile projection. Snapshots have no per-event sources;
  final event rows do.
- Relay `end`: `pending`, `eose`, `timeout`, `closed`, `failure` or `stopped`.
  Intermediate clean/EOSE describes evidence so far, not process success.
- Stop retires leases and joins store/network owners before final snapshot,
  event rows, terminal relay rows and `stopped`. Require exit status and `stopped`.

| Limit / exit | Rule |
|---|---|
| Store | 8192 events; window limit does not bound traffic |
| Retention | Conservative uncertainty beyond capacity; no complete-delivery claim |
| Output | Each row flushed; 500 ms write budget; broken/blocked stdout exits 1 after cleanup |
| Exit 0 | All final source evidence clean and retention certain |
| Exit 1 | Partial/dirty evidence, interruption, invalid stdin or I/O failure |

Stderr is best effort and control-escaped. Output failure can omit final records.
Stop retires leases independently of output, though a pending row must complete
or fail before successful final output. Blocking stdio can persist until process
exit; abrupt termination cannot promise graceful teardown. Linux runtime coverage.

## Unix restart checkpoints

```sh
kili req --live --author "$AUTHOR" --kind 1 --limit 20 \
  --timeout-ms 1000 --checkpoint-in /private/cache/previous \
  --checkpoint-out /private/cache/next ws://127.0.0.1:7777/
```

Use either checkpoint flag or both. All current filter, limit, timeout and relay
arguments remain required. Finite reads and publication reject checkpoint flags.

| Path | Requirement |
|---|---|
| Input | Trusted immutable regular file, no group/other access, private immediate parent |
| Output | Fresh filename and absent `.tmp` sibling under an existing private parent |
| Both | Reject file/direct-parent symlinks and parent traversal; caller controls ancestors |
| Size / capacity | At most 16 MiB input, 8192 retained events; restored rows reverified and current filters reapplied |

Save runs after monitors and owners retire, including orderly failure when cleanup
succeeds. It uses no replacement, a private staged file, file sync and directory
sync; creates no directories. Crash or finalization failure can leave published
output or staging. Inspect both even after error. Save/finalization failure exits
1 with inspection warning, never successful `stopped`. No power-loss or hostile
same-UID/ancestor-replacement guarantee. Do not edit the private checkpoint format.

Restored snapshots may be stale. Their initial revision is the coalescing baseline.
Stored sightings remain historical; relay rows describe this invocation only.
Restored rows contribute to retention uncertainty. Cache never supplies destinations,
fresh timestamps, signing permission or execution grants, and never reconnects by itself.
