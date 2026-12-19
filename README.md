# applecider-cli

Finite/live verified Nostr requests and pre-signed event publication through public Applecider SDK APIs.
Network commands use explicit loopback peers only. `verify` works offline.

```sh
cargo build --locked --offline
target/debug/applecider-cli req --help
target/debug/applecider-cli req \
  --author 79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798 \
  --kind 1 --limit 20 --timeout-ms 1000 ws://127.0.0.1:7777/
```

Offline builds need cached dependencies. Initial cache setup: `cargo fetch --locked`.
Example needs an independently started loopback Nostr relay.

[Command contract](docs/req.md) covers bounds, JSONL, exits, evidence and omissions.
[Live req contract](docs/live-req.md) covers `req --live`, snapshots and stdin stop.
[Publication contract](docs/publish.md) covers stdin preflight, ACKs and uncertainty.
[Offline verify](docs/verify.md) covers single-object and streaming JSONL verification,
public API map and compatibility scope.
[Checks](docs/testing.md) covers process tests and downstream SDK replay.
[Development rules](AGENTS.md).

Linux [scheduled publication](docs/schedule.md): explicit create/show/cancel/run,
verified pre-signed event, durable private storage. Intent grants no execution
permission. Run requires fresh exact ID and sole-destination grant. No signing or retries.
