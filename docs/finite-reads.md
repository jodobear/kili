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

`event` preserves all seven signed fields; unsigned extensions are ignored.
`sources` lists sorted canonical URLs supplying retained verified copies. Check
each source's own relay row; a valid event does not imply a clean source.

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

| Command | Selectors | Output |
|---|---|---|
| `filter` | Author/kind/limit and optional dates/tag | Raw filter JSON; offline |
| `fetch` | Author/kind/limit, timeout, relays; optional dates/tag | Event rows, then relay rows |
| `count` | Same author selection as fetch | Distinct selected IDs in one count row, then relay rows; not protocol COUNT |
| `profile` | Author, timeout, relays only | SDK current kind-0 event, or clean miss; winner-specific sources |

| Optional selector | Rule |
|---|---|
| `--since SEC`, `--until SEC` | Inclusive u64 seconds; zero allowed, inverted interval refused |
| `--tag NAME VALUE` | One occurrence total; ASCII-letter name, literal value up to 255 UTF-8 bytes; empty `d` allowed |
| `fetch --replies-to HEX` | Kind 1 from any author with matching `e` tag; requires limit/timeout/relays; rejects author/kind/tag/date selectors |

```sh
kili fetch --replies-to "$ROOT_HEX" --limit 20 --timeout-ms 10000 "$RELAY"
```

Root ID is 64 lowercase hex digits. Matching includes mentions, not verified
ancestry. For ancestry, extract signed event objects into JSONL, retain source
rows separately, then run:

```sh
kili thread inspect --root root.json --events notes.jsonl --limit 20
```

Profile keeps malformed metadata content if it is the current event; no older
fallback. Lower ID wins timestamp ties. Count deduplicates IDs; accepted-frame
evidence does not. All network commands share [results](#results),
[limits/exits](#bounds-and-exits) and [public-read rules](#public-reads).
