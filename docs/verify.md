# Offline verify

```sh
kili verify < signed-event.json
kili verify --jsonl < signed-events.jsonl
kili verify --help
```

No relay, credential or signer access. Default mode reads one event object
through EOF; pretty JSON allowed. `--jsonl` processes one event per LF-delimited
record, flushes each result before processing next record. Reads may consume
later lines within the 4096-byte chunk. Final nonempty record
needs no LF. Duplicate records each get a result. Empty stream fails exit 1;
JSONL empty stream emits no records. Blank lines are invalid records. Trailing LF
adds no extra record. CR counts as input, including CRLF; JSON whitespace allowed.

Each input object/record has 65536-byte limit, including whitespace. JSONL LF
separator excluded. Verification has no outbound EVENT-size restriction.
Retained input at most 65536 bytes plus 4096-byte read chunk; parsed values also
bounded by record size. Oversize records drain without retention through LF or
EOF, emit one error, then JSONL continues. Invalid UTF-8 also affects only its
record. No overall stream-size limit or input time deadline. Ctrl-C exits 1.

Original seven signed fields required exactly once. Unknown keys, escaped
repeated keys, missing fields, non-object values, EVENT envelopes and trailing
JSON values rejected. Same strict parser as publication. Applecider verifies
encodings, ID and signature. No field normalization, tag sorting, deduplication,
signing or cryptographic implementation. Verification never reports an ID from
an invalid event.

Each result has exactly five keys. Index starts at 1, advances for every record:

```json
{"type":"verify","index":1,"valid":true,"id":"...","error":null}
{"type":"verify","index":2,"valid":false,"id":null,"error":"invalid-event"}
```

Errors are static codes: `too-large`, `invalid-event`, `id-mismatch`,
`invalid-signature`, `malformed-id`, `malformed-pubkey`, `malformed-signature`,
`kind-out-of-range`, `empty-tag`, `verification-failed`. Last code covers future
SDK verification categories. Output never includes input fragments, unverified
IDs or SDK parser diagnostics. Invalid records recover independently but keep
final exit 1. Successful records return verified ID only, not reconstructed event.

Exit 0 requires at least one result, all valid, successful I/O. Exit 1 covers
invalid/empty input, interrupted input, read/output errors. Exit 2 covers usage:
unknown/repeated options, positional arguments, non-UTF-8 argv. Only `--jsonl`
accepted; help exits 0. Each output write/flush has existing 500 ms deadline;
stderr diagnostics best effort, 50 ms. Output failure stops processing, exits 1,
may leave incomplete/missing records. Consumers must check process exit.

## Public API map and compatibility scope

| CLI command | Public Applecider API |
|---|---|
| `req` | `RelayPool<ReadRelayFactory>`, `WebSocketClient::refresh`, verified ingestion, `EventStore::timeline` and source sightings |
| `req --live` | `WebSocketClient::follow`, SDK timeline/report reads and lease retirement |
| `publish` | `VerifiedEvent::try_from`, `ClientMessage::to_json`, pooled relay `publish_with_timeout` |
| `verify` / `verify --jsonl` | SDK `Event` deserialization, shared strict seven-field policy, `VerifiedEvent::try_from` |

Nak-style workflows still require this CLI's documented arguments and schemas.
No drop-in compatibility claim for any nak version. Offline verification accepts
original event objects only and returns indexed five-key records. It has no relay
or signer access. `req` requires bounded explicit author and kind filters; `publish` accepts
pre-signed events only. Finite `req`, `fetch`, `count` and `profile` also accept an explicit
`--public-read` WSS grant per destination. Live reads, publication and scheduling
stay loopback-only. Verification remains offline.
See [finite requests](finite-reads.md), [live requests](live-req.md), [publication](publish.md)
and [Linux scheduling, including sign-later](schedule.md) before adapting scripts.
