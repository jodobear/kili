# Verify signed events

```sh
kili verify < event.json
kili verify --jsonl < events.jsonl
```

Offline ID/signature verification. No relay, credential or signer access.

| Input | Rule |
|---|---|
| Default | One JSON event through EOF; pretty JSON allowed |
| `--jsonl` | One event per LF-delimited record; final record needs no LF |
| Event | Original seven signed fields exactly once; reject unknown/duplicate keys, envelopes and trailing JSON |
| Size | 65536 bytes per object/record including whitespace, excluding separator LF |
| Invalid/oversize record | Emit one error; JSONL drains through LF/EOF and continues |
| Blank / empty input | Invalid; empty JSONL emits no rows |
| CRLF | CR counts toward size; JSON whitespace allowed |
| Time | No input deadline; Ctrl-C exits 1 |

Duplicate records each receive a result. Verification changes no signed values.
Output flushes before processing the next record; input may read ahead 4096 bytes.
Retained raw input is bounded to the record cap plus that chunk.
No publication EVENT-size restriction applies to offline verification.

## Results

```json
{"type":"verify","index":1,"valid":true,"id":"...","error":null}
{"type":"verify","index":2,"valid":false,"id":null,"error":"invalid-event"}
```


Index starts at 1 and advances for every record. Invalid events expose neither
input fragments nor an unverified ID. Valid output contains the verified ID,
not a reconstructed event.

| Error codes | Meaning |
|---|---|
| `too-large` | Record exceeds input cap |
| `invalid-event` | Invalid JSON, UTF-8, shape or fields |
| `id-mismatch`, `invalid-signature` | Verification failed |
| `malformed-id`, `malformed-pubkey`, `malformed-signature`, `kind-out-of-range`, `empty-tag` | Invalid event encoding |
| `verification-failed` | Other SDK verification failure |

| Exit | Meaning |
|---|---|
| 0 | At least one result, all valid, successful I/O |
| 1 | Invalid/empty input, interruption, read or output error |
| 2 | Invalid arguments, including non-UTF-8 argv |

Only `--jsonl` and help are accepted. Output write/flush budget is 500 ms;
diagnostics are best effort, 50 ms. Failed output stops processing and may leave
incomplete records. Always check exit status.
