# Scripted relay

From the repository root, start one relay and keep stdin open.

```sh
cargo build --locked --offline
target/debug/applecider-cli serve --scenario relay/scenarios/read.json
```

Copy the full `url` from the first JSONL record, including the trailing slash.
In a second terminal, substitute it for `$URL`.

```sh
target/debug/applecider-cli req \
  --author 385c3a6ec0b9d57a4330dbd6284989be5bd00e41c535f9ca39b6ae7c521b81cd \
  --kind 1 --limit 10 --timeout-ms 3000 "$URL"
```

The relay sends the same signed event twice, then EOSE. The client returns one
event. Enter `stop` or close stdin to release the listener. Start a new process
per independent relay. Each binds an ephemeral port on 127.0.0.1 and handles
one active client. Script cursors survive reconnects. Pending replies do not.

## Scenarios

| Mode | Behavior | Example |
|---|---|---|
| `ordered_reads` | Match the next REQ filter array exactly. | [Changing history caps](scenarios/capped-history.md) |
| `concurrent_reads` | Allow distinct independent requests alongside ordered reads. | [Sibling tests](tests/concurrent/mod.rs) |
| `publication` | Match signed events in order. Accept, reject, disconnect or stay silent. | [Publish](scenarios/publish.json), [mixed](scenarios/read-interrupted-publish.json) |

Use signed fixtures. Scripts up to 1 MiB can specify 128 fixtures and 256
expectations. The relay validates scripts before binding. Actions use a delay
of 0 to 30,000 ms from admission. An empty action list means silence.
A missing acknowledgment leaves delivery unknown. Never resend automatically.

Script actions select replies. No general store, signing, public bind or TLS.
Stop cancels outstanding timers. Exit 2 reports invalid input or relay failure.
Run `cargo test --locked --lib --test serve_process` for parser and wire tests.

Source and signed fixtures come from applecider-dev-relay at
`4febec0c8a3a3873fe1f806eb388fc8142b3a820`. The read fixture comes from
Applecider's `UNUSUAL_TAGS` at `abca682bb9deedab0e4b907c29dbcd75ecc7df1c`.
