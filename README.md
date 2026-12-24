# Kili

A Nostr development tool for coding agents and people. It is a Rust port of
[nak](https://github.com/fiatjaf/nak), in progress. See [where it is going](#direction).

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

Diagnostics start with `kili:`.

Offline builds need cached dependencies. Initial cache setup: `cargo fetch --locked`.
Example needs an independently started loopback Nostr relay.
Main help lists commands. Use parent help for modes such as `id inspect`,
`req --live` and `schedule run`: `kili id --help`, `kili req --help` and
`kili schedule --help`. Typed drafts and thread inspection also have scoped
help, such as `kili draft reply --help` and `kili thread inspect --help`.
Help exits without reading stdin or contacting a relay. Examples use caller-supplied signed files and explicit owned loopback peers.

For a finite public read, replace every positional URL with a separate
`--public-read wss://host.name/` pair. Choose your own relays. They see your IP
and filter. Only finite `req`, `fetch`, `count` and `profile` accept this option.
Live reads, publishing and scheduling stay loopback only.

## Available on the default branch

Supply your own signed event file for an offline check:

```sh
kili verify < signed-event.json
```

Verification sends nothing. It exits after EOF; Ctrl-C stops it. For network
reads, supply a timeout and each approved relay. Author queries require an
author, kind and limit. `fetch --replies-to` takes a root ID and limit instead.
`profile` takes an author and rejects `--limit`. The relay sees your IP and
filter. Check exit status as well as JSONL results.
These are default-branch capabilities, not a claim of a published release.

| Capability | Available now | Boundary and contract |
|---|---|---|
| Public read | Finite `req`, `fetch`, `count`, `profile` | One explicit WSS grant per destination; no AUTH or retries. [Reads](docs/req.md#public-reads) |
| Partial read | Verified events and ordered relay evidence | Keep verified rows; incomplete sources or retention uncertainty force exit 1. [Finite results](docs/finite-reads.md) |
| Offline | `verify`, `id`, `filter`, unsigned `draft`, `thread inspect` | No relay or signing. Pointer hints grant no access. [Offline commands](docs/offline.md), [verification](docs/verify.md) |
| Loopback only | Live reads and opt-in checkpoints | Restored data grants no connection. [Live reads](docs/live-req.md) |
| Loopback only | Pre-signed publication and Linux scheduled jobs | Fresh exact host authorization; uncertain sends never justify automatic replay. [Publication](docs/publish.md), [host contract](docs/schedule-host.md) |
| Loopback only | Scripted relay via `serve --scenario PATH` | Owned test peers, bounded scenarios. [Relay](relay/README.md) |
| Unsupported | Public publication, key custody and implicit routing | Public read grants never authorize these actions. |

[Checks](docs/testing.md) covers executable regressions and SDK replay.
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

## Direction

Kili should be the cheap, direct and predictable way to work with Nostr from a
command line. It will keep nak's commands and change them only for a reason. The
commands above came first and will change to match. See
[product direction](docs/PRODUCT.md), the [nak map](docs/NAK.md) and
[command design](docs/UX.md).
