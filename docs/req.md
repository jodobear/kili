# Finite req

This page describes current behavior. `req` will change to match nak. See
[command design](UX.md).

For `req --live`, see [live contract](live-req.md). This page covers finite mode.

```text
kili req --author HEX --kind KIND --limit N --timeout-ms MS URL [URL ...]
```

All four options required exactly once. Options may appear between URLs.
Unknown flags, missing values, repeated filter or timeout options and duplicate URLs fail
before any connection. Non-UTF-8 OS arguments also fail before contact with
generic diagnostic and exit 2. No stdin filters, config files or ambient destinations.
`--help`, `-h` and `req --help` print stable help, exit 0.

| Input | Accepted |
|---|---|
| Author | Exactly 64 lowercase hex digits |
| Kind | Decimal integer 0..=65535 |
| Limit | Decimal integer 1..=1000 |
| Timeout | Decimal milliseconds 1..=60000 |
| Relays | 1..=8 distinct explicit URLs |
| Loopback URL | `ws://127.0.0.1:PORT/` or `ws://[::1]:PORT/`, port 1..=65535 |

Loopback uses neither DNS nor TLS. All modes reject redirects, credentials,
non-root paths, query strings and fragments.
IPv6 loopback requires local IPv6 support. Leading decimal zeroes accepted.
URLs canonicalize through SDK relay identity; port 80 becomes implicit in output.

## Public reads

For finite `req`, `fetch`, `count` or `profile`, replace each positional URL with
`--public-read wss://host.name/`. Each flag grants one destination for this
invocation. Use 1 to 8 distinct lowercase DNS names, a trailing slash and no
explicit port. Mixing public and loopback destinations fails before contact.

```sh
kili req --author "$AUTHOR" --kind 1 --limit 5 --timeout-ms 10000 --public-read "$RELAY"
```

Set `AUTHOR` to a public author key and `RELAY` to an approved WSS URL.
The relay sees your IP and filter. The SDK checks every resolved address and
verifies the TLS certificate for the requested hostname. Only public addresses
qualify. Kili sends no AUTH and follows no relay hints. Use the ordered relay
records to distinguish failures and clean misses. Live reads, checkpoints,
publication and scheduling never accept a public read grant.

## Results

Each peer gets one concurrent finite request with author, kind and wire limit.
No retries. Deadline covers its request, including connection setup.
Relay limits remain advisory. CLI filters and verifies received events locally,
deduplicates IDs, then selects at most N retained events across peers.
Public SDK owns signature/ID verification, store admission, source sightings and
selection. Order: newest `created_at` first, ascending event ID on ties.
Each process starts with an empty store. No persistence.

Stdout contains JSONL only. Each record flushes before next record.
CLI waits for every source to end before writing sorted events, then writes
one relay record per URL in argument order. Content remains JSON escaped.
JSONL escapes C0 controls, DEL and C1 controls. Only record-separating newlines
remain raw. JSON decoding restores exact event content, tags, signed fields and
diagnostic strings, including literal backslash sequences. Ordinary Unicode stays
UTF-8. CLI changes serialization spelling only, never signed event values.
Stderr contains human diagnostics; untrusted text cannot inject raw terminal controls.
Stderr writes are best effort. A write failure keeps operation's exit code and
does not suppress valid partial JSONL. Usage stays 2; runtime/output errors stay 1;
clean results stay 0.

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

Admission failure emits `failure`, `clean:false`, diagnostic and evidence flags;
counts absent because no SDK report exists. Consumers must allow absent counts.
Relay diagnostic strings have no stable machine grammar. Use `end` and counts.
Malformed non-EVENT protocol frames, unrelated subscription replies and unknown
messages can be ignored by SDK; clean does not certify all wire traffic.

EOSE following invalid events stays `end:eose, clean:false`. A clean source
remains separately clean when another source times out. Accepted notes survive
source failure. Event records alone never establish clean completion.

## Bounds and exits

8 concurrent reads; 8192 stored events; 64 KiB per WebSocket message/frame.
SDK connection and operation queues each hold 256 entries. Loss ends affected
read as failure. Oversize messages fail transport. SDK store may evict oldest
insertions after 8192 distinct events. CLI conservatively marks all reports
`retention_uncertain:true` when accepted counts exceed 8192, including duplicates.
This flag forces exit 1 even when each relay's evidence remains clean.
Selection then covers retained events only. No global-newest claim after eviction.

Timeout is an operation deadline, not a strict process runtime bound.
Verification and scheduling can delay timers. Cleanup joins both SDK and
network drivers. WebSocket close handshake waits at most 250 ms per peer.
SDK refresh leases stop before driver joins. Ctrl-C cancels reads, joins owners,
prints diagnostic, exits 1 without result records. Stdin EOF has no effect.
SIGKILL and external process termination cannot guarantee graceful teardown.

| Exit | Meaning |
|---|---|
| 0 | All source evidence clean, no retention uncertainty; empty result allowed |
| 2 | Usage rejected before contact; no JSONL |
| 1 | Partial result, failed source, retention uncertainty, interruption or output/I/O failure |

Broken stdout can leave a truncated record or incomplete stream. Check process
exit and require one relay record per requested URL before accepting completion.
Sources already shut down before stdout writes, including failure writes.

## Scope and nak differences

Finite requests read from loopback peers or explicitly authorized WSS relays.
Compared with nak-style workflows, Kili requires explicit bounded author/kind
filters, verifies received notes and reports source outcomes as structured JSONL.
Finite reads reject arbitrary filter JSON and implicit relays. They never sign,
publish, or start a scheduled job.

Pinned Applecider revision:
`22872545f7f987000586c97e7a74effe40296c75`.
No SDK internals or local SDK edits.
