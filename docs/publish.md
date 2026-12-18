# Publish pre-signed events

```sh
applecider-cli publish --timeout-ms 700 ws://127.0.0.1:7777/ < signed-event.json
```

Stdin contains one signed Nostr event object. CLI waits through EOF before
validation or relay contact. Input, including whitespace, must fit 65536 bytes.
Actual outbound SDK EVENT serialization must also fit 65536 bytes. Oversized
stdin drains through EOF with bounded retained bytes before exit 2. Stdin has
no time deadline; Ctrl-C cancels waiting input with exit 1.

All original seven fields required exactly once: `id`, `pubkey`, `created_at`,
`kind`, `tags`, `content`, `sig`. Unknown keys, repeated keys, escaped duplicate
names, invalid UTF-8, trailing values and invalid ID/signature fail before contact.
Applecider verifies ID/signature. CLI never signs or changes signed field values.

`--timeout-ms` required exactly once, decimal 1..=60000. Options may appear
between destinations. Same [req URL policy](req.md) applies: 1..=8 distinct
canonical loopback URLs with explicit port, `ws://127.0.0.1:PORT/` or
`ws://[::1]:PORT/`. Leading decimal zeroes accepted; port 80 canonicalizes away.
No DNS, TLS, credentials, paths beyond root, queries, fragments or redirects.
Invalid flags, arguments or input exit 2 with no contacts. `publish --help`
prints help and exits 0.

Each relay gets one concurrent SDK publication attempt, including setup within
its deadline. No retries, persistence, scheduling or implicit destinations.
SDK correlates OK by event ID. Wrong-ID and malformed OK cannot acknowledge
this publication; later valid correlated OK can still complete it.

Each flushed JSONL record has exactly these fields, in destination argument
order. Object key order carries no meaning.

```json
{"type":"publish","relay":"ws://127.0.0.1:7777/","id":"...","outcome":"accepted","message":""}
```

| Outcome | Evidence |
|---|---|
| `accepted` | Matching valid OK with accepted true |
| `rejected` | Matching valid OK with accepted false |
| `unsent` | SDK proves pre-admission failure, including HTTP 403 |
| `unknown` | No conclusive ACK, including lost reply, timeout, lag, cancellation or uncertain transport failure |

`message` contains decoded ACK text verbatim, including empty text. It is null
without an ACK. JSONL escapes control characters, including DEL and C1, while
preserving exact decoded text and literal backslashes. Internal errors go to
escaped best-effort stderr, bounded to 50 ms per diagnostic.

Unknown never means rejection and never grants retry permission. Accepted means
this relay reported acceptance; it proves no network coverage or durability.
Exit 0 requires every destination accepted and successful shutdown/output.
Partial outcomes, cancellation, shutdown or output failure exit 1. Invalid
usage/input before contact exits 2. Results require both complete records and
process exit; broken output may omit records.

All operation leases retire before transport shutdown and output. Transport
owner joins within 2 seconds; deadline failure aborts and joins it, exits 1.
WebSocket close budget is 250 ms per peer. Each stdout write/flush has 500 ms
budget. Tokio blocking stdio work may remain until explicit process exit.
Operation timeouts depend on runtime scheduling. Abrupt external termination
cannot promise graceful cleanup. Publication needs no SDK store driver.

Native process tests cover correlation, uncertainty, EOF gating, validation,
HTTP rejection, argument order, exact ACK text and socket teardown. Unix adds
SIGINT; Linux adds failing stdout/stderr. Frozen runner adds exact 65536/65537
wire boundaries and receipt/ACK/contact counts. Evidence covers owned Linux
loopback only, not public relays, Windows, IPv6 runtime or performance.
