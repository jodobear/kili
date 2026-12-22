# Kili

Finite/live verified Nostr requests and pre-signed event publication through public Applecider SDK APIs.
Client commands use explicit loopback peers by default. [Scripted relay](relay/README.md) runs on localhost. `verify` works offline.

```sh
cargo build --locked --offline
target/debug/kili --help
target/debug/kili serve --help
target/debug/kili req --help
target/debug/kili req \
  --author 79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798 \
  --kind 1 --limit 20 --timeout-ms 1000 ws://127.0.0.1:7777/
```

Upgrading from `applecider-cli`? Use `kili` in scripts, Cargo commands and binary paths.
Diagnostics now start with `kili:`. JSONL, checkpoints and scheduled jobs keep their formats.

Offline builds need cached dependencies. Initial cache setup: `cargo fetch --locked`.
Example needs an independently started loopback Nostr relay.
Main help lists commands. Each command's `--help` gives its inputs, limits,
examples, results and exit status. Help exits without reading stdin or contacting
a relay. Examples use caller-supplied signed files and explicit owned loopback peers.

For a finite public read, replace every positional URL with a separate
`--public-read wss://host.name/` pair. Choose your own relays. They see your IP
and filter. Only finite `req`, `fetch`, `count` and `profile` accept this option.
Live reads, publishing and scheduling stay loopback only.

[Command contract](docs/req.md) covers bounds, JSONL, exits, evidence and omissions.
[Live req contract](docs/live-req.md) covers `req --live`, snapshots and stdin stop.
[Publication contract](docs/publish.md) covers stdin preflight, ACKs and uncertainty.
[Offline verify](docs/verify.md) covers single-object and streaming JSONL verification,
public API map and compatibility scope.
[Checks](docs/testing.md) covers process tests and downstream SDK replay.
[Development rules](AGENTS.md).

Use `kili draft reply --help` for marked replies, reactions and reposts.
Supply signed files and an explicit author and timestamp. Reply drafts name the
root and immediate parent. Only explicit mentions and those authors receive
notification tags.

Use [`fetch --replies-to`](docs/finite-reads.md) to retrieve verified notes
that reference a root across authors. A parent's marked root is a signed claim.
Use `kili thread inspect --help` to check parent chains offline. Missing parents
remain unresolved.

Typed drafts check the 65536-byte signed EVENT budget before output. Scheduling
also limits stdin to 65536 bytes. Escaped control characters can make a JSONL
draft exceed the input limit even if the signed frame would fit.

Linux [scheduled publication](docs/schedule.md) supports explicit create/show/cancel/run
with durable private storage. Jobs contain a verified pre-signed event or an unsigned
intent created with `--mode sign-later`. Stored intent grants no execution permission.
Each run requires a fresh exact ID and complete ordered grant for 1 to 8 stored
loopback destinations. Sign-later also requires the
expected public key, fresh correlation and private host pipes. The host must
independently authorize intent and destinations before supplying a signed response.
Copying stored values into argv grants no permission. The CLI never signs or
launches a signer. No daemon, retries or resumed destination suffix.

Release policy, candidate workflow and publication setup: [Releases](docs/RELEASING.md).

Offline preparation: [public identifiers and unsigned drafts](docs/offline.md).

[Finite selections](docs/finite-reads.md) covers offline `filter`, bounded `fetch`
and `count`, and current `profile` reads. These retain explicit relay grants,
verification and per-source evidence.
