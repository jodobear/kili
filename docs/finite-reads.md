# Finite reads

Current behavior. Planned nak compatibility lives in [command design](UX.md).
For streaming and checkpoints, see [live req](live-req.md).

```sh
kili req --author "$AUTHOR" --kind 1 --limit 10 --timeout-ms 3000 "$URL"
kili fetch --author "$AUTHOR" --kind 1 --limit 10 --timeout-ms 3000 "$URL"
```

## Inputs

| Input | Accepted |
|---|---|
| Author | Exactly 64 lowercase hex digits |
| Kind | Decimal integer 0..=65535 |
| Limit | Decimal integer 1..=1000 |
| Timeout | Decimal milliseconds 1..=60000 |
| Relays | 1..=8 distinct explicit URLs |
| Loopback URL | `ws://127.0.0.1:PORT/` or `ws://[::1]:PORT/`, port 1..=65535 |


- Finite `req` requires `--author`, `--kind`, `--limit` and `--timeout-ms`
  exactly once. Reject unknown flags, repeated singleton options, duplicate
  destinations and non-UTF-8 arguments before contact. Multiple `--public-read`
  grants are allowed. Other commands use the selectors listed below.
  No stdin filters or ambient relays.
- Loopback URLs require an explicit port. Reject credentials, redirects, paths,
  queries and fragments. Port 80 becomes implicit in canonical output.
- Each peer receives one concurrent request. Deadline includes connection setup.
  No retries. Verify/filter locally, deduplicate IDs, select at most N retained
  events across peers. Sort newest first, then ascending ID.

## Public reads

Replace each positional URL with `--public-read wss://host.name/` for finite
`req`, `fetch`, `count` or `profile`. Use 1 to 8 distinct lowercase DNS names,
trailing slash, no explicit port. Never mix public and loopback destinations.

The relay sees your IP and filter. The SDK checks resolved addresses and TLS
hostname; only public addresses qualify. No AUTH or routing from hints. This grant
never authorizes live reads, checkpoints, publication or scheduling.

## Results

Wait for every source, then emit sorted event rows and one relay row per URL in
argument order. Preserve verified rows on partial failure. Check process exit and
all relay rows before treating output as complete. Stderr is diagnostic only.

Event record:

```json
{"type":"event","event":{"id":"...","pubkey":"...","created_at":10,"kind":1,"tags":[],"content":"hello","sig":"..."},"sources":["ws://127.0.0.1:7777/"]}
```

`event` contains all seven signed NIP-01 fields, including full content, tags and
signature. SDK ignores unsigned extension fields. `sources` contains sorted
canonical URLs that supplied verified matching copies retained by store.
Join each source URL with its relay record. A source can supply valid notes and
still have dirty evidence. No source borrows another source's EOSE.

Relay record:

```json
{"type":"relay","relay":"ws://127.0.0.1:7777/","end":"eose","error":null,"clean":true,"coverage":"unknown","retention_uncertain":false,"accepted":1,"invalid":0,"unmatched":0,"undecodable":0,"dropped":0,"future_dated":0,"id_mismatch":0,"id_mismatch_control":0}
```

| Field | Meaning |
|---|---|
| `end` | `eose`, `timeout`, `closed` or `failure` |
| `error` | Null on EOSE; escaped relay reason or diagnostic otherwise |
| `clean` | EOSE with zero invalid, unmatched, undecodable, dropped and future-dated counts |
| `coverage` | Always `unknown`; EOSE never establishes historical or network coverage |
| `retention_uncertain` | Total accepted frame count exceeds 8192; possible eviction |
| `accepted` | Verified matching frames store accepted, including duplicate IDs |
| `invalid` | Matching decoded events failing ID/signature/encoding verification |
| `unmatched` | Decoded events outside author/kind filter; SDK skips verification |
| `undecodable` | Matching subscription EVENT objects SDK could not decode |
| `dropped` | Verified matching events refused by full store |
| `future_dated` | SDK profile rejection count; kind-1 path leaves zero |
| `id_mismatch` | Subset of invalid with wrong computed ID |
| `id_mismatch_control` | Subset of ID mismatches with nonstandard control escapes |


- Admission failure emits `failure`, `clean:false` and a diagnostic; counts may be
  absent. Match `end` and counts, not diagnostic wording.
- EOSE does not establish history coverage. Invalid events can accompany EOSE.
  Unrelated protocol frames may be ignored; `clean` does not certify all traffic.
- Output escapes terminal controls while preserving decoded signed values. Each
  JSONL row flushes separately. Failed stdout may leave a truncated stream;
  failed diagnostic writes do not discard valid partial output.

## Bounds and exits

| Bound | Value / behavior |
|---|---|
| Concurrent reads / stored events | 8 / 8192 |
| WebSocket frame or message | 65536 bytes; excess fails transport |
| Connection and operation queues | 256 entries each; loss fails affected read |
| Retention | Accepted frames over 8192 conservatively flag possible eviction, even duplicates |
| Cleanup | Retire leases, join drivers; close handshake up to 250 ms per peer |
| Exit 0 | All sources clean, no retention uncertainty; empty allowed |
| Exit 1 | Partial/failure, retention uncertainty, interruption or output error |
| Exit 2 | Usage refused before contact; no JSONL |

No global-newest guarantee after eviction. Each process starts with an empty
store. Timeout is not a strict process-runtime bound. Ctrl-C joins owners and
exits 1 without result rows; stdin EOF has no effect. SIGKILL cannot guarantee
cleanup. Reads never sign, publish or grant scheduled execution.

## Filter, fetch, count and profile

`filter` prints one JSON filter without an envelope or network operation.
`fetch` uses the [finite JSONL schema](#results). Each event row pairs
the signed `event` with its sorted `sources`. One `relay` row per URL follows
in argument order. A clean empty result has only relay rows and exits 0.

Keep verified event rows on partial results. Match each source URL to its
relay row and check `clean`. Even if all relays are clean, a shared
`retention_uncertain: true` means the store may have evicted events and
forces exit 1. Check the exit status and reject truncated streams or missing
relay rows before accepting the output.

`count` emits one count record instead of events, then preserves all relay
records. Author queries require `--author HEX --kind N --limit N`. Both
`fetch` and `count` require a timeout and explicit relays.

Optional `--since SEC` and `--until SEC` are inclusive unsigned 64-bit seconds.
Zero is valid; inverted intervals refuse. One optional `--tag NAME VALUE` accepts
one ASCII-letter name and one literal value up to 255 UTF-8 bytes, including empty
d. Commas stay literal. A second --tag refuses even with a different name.

Only `fetch` also accepts a root event ID instead of author and kind.

```sh
kili fetch --replies-to "$ROOT_HEX" --limit 20 --timeout-ms 10000 "$RELAY"
```

Use the full 64-digit lowercase hex event ID. For WSS use
`--public-read "$RELAY"` in place of the positional URL. This query requests
kind 1 notes from any author with an `e` tag naming the root. It rejects
author, kind, tag and time selectors. Kili verifies signatures and filter
matches. A mention can match, and a parent may be missing.

For ancestry checks, save the signed root separately. Extract each event
object from the event records into a JSONL file. Keep the original source
records for provenance. Run `kili thread inspect --root root.json --events
notes.jsonl --limit 20` offline to verify the supplied parent chains.

Count means distinct verified IDs selected after the shared limit in the retained
store. Accepted-frame evidence includes duplicates; count does not. An empty clean
selection gives zero. Missing/dirty peers keep valid partial output and exit 1.
Coverage stays unknown. This is not protocol COUNT or a historical total.

`profile --author HEX --timeout-ms MS URL...` sends kind 0/limit 1. It returns at most
one signed event from the SDK current slot, with sightings for that event only.
Malformed metadata content stays current; the command never substitutes older
readable content. Lower ID wins a timestamp tie. Clean miss emits no event, while
ordered relay evidence remains. Profile refuses other selectors.

Use 1 to 8 distinct numeric-loopback ws URLs or replace each URL with
`--public-read wss://host.name/`. See [public reads](#public-reads).
Never mix the two. Limit 1..1000, timeout 1..60000 ms. No retries,
implicit destinations, hints or checkpoint grants. Input errors exit 2 before contact. Partial, interrupted or output failure
exits 1; clean result exits 0. The same verification, local filter admission, 8192
store capacity, conservative retention reports and owner retirement apply across
finite reads. Output is JSONL except raw offline filter JSON; diagnostics use stderr.
