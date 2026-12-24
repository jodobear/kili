# Kili

A command-line tool for developing on Nostr, made for coding agents and people.
It is a Rust port of [nak](https://github.com/fiatjaf/nak), in progress.

- Reads, checks and prepares events today. It cannot create keys or sign yet.
- Prints JSON on stdout and diagnostics on stderr.
- Verifies every event it reads.
- Reports what happened at each relay.

## Try it

There is no published release. Build it with Rust 1.100.1:

```sh
cargo build --locked
target/debug/kili --help
```

Start the scripted test relay and copy the `url` it prints. It runs until you
type `stop` or close its stdin:

```sh
target/debug/kili serve --scenario relay/scenarios/read.json
```

Read from it in a second terminal. Put the copied address in `URL`:

```sh
target/debug/kili req \
  --author 385c3a6ec0b9d57a4330dbd6284989be5bd00e41c535f9ca39b6ae7c521b81cd \
  --kind 1 --limit 10 --timeout-ms 3000 "$URL"
```

## What works

| Task | Status | Today | Planned |
|---|---|---|---|
| Read events | Partial | [`req`](docs/finite-reads.md) for one author and one kind. [`fetch`](docs/finite-reads.md) adds dates, one tag and replies to a note. | Any nak filter |
| Watch new events | Partial | [`req --live`](docs/live-req.md), local relays only | `req --stream` on any relay |
| Verify events | Works | [`verify`](docs/verify.md) | Silent when valid, as in nak |
| Convert identifiers | Works | [`id`](docs/offline.md#public-pointers) for public ones | `encode` and `decode` |
| Filter events | Partial | [`filter`](docs/finite-reads.md) prints a filter | `filter` matches events, `req --bare` prints |
| Count events | Partial | [`count`](docs/finite-reads.md) downloads, then counts | Ask the relay for the count |
| Show a profile | Partial | [`profile`](docs/finite-reads.md) by hex key, as a signed event | Names and readable output |
| Look up an nevent or a name | Not yet | `id preview` prints the filter for an nevent or naddr | `fetch` with nak's meaning |
| Create keys and sign | Not yet | [`draft`](docs/offline.md) prepares unsigned events | `key` and `event` |
| Send events | Partial | [`publish`](docs/publish.md) for signed events, local relays only | `event` to any relay |
| Run a test relay | Partial | [`serve --scenario`](relay/README.md) replays a script | `serve` stores events in memory |
| Find a user's relays | Not yet | | `relays`, `outbox list` and `relay` |
| Check a reply thread | Works | [`thread inspect`](docs/offline.md#replies-and-thread-inspection), offline | Stays |
| Schedule a send | Works | [`schedule`](docs/schedule.md) on Linux, local relays only. Each run needs fresh authorization. | Stays |

Limits today:

- Name 1 to 8 relays per command. Kili has no default relays.
- Local relays need a full address such as `ws://127.0.0.1:7777/`.
- Public relays need `--public-read wss://host.name/`, and only for `req`,
  `fetch`, `count` and `profile`. The relay sees your IP address and filter.
- Exit 0 means complete, 1 means failed or partial, and 2 means bad input.
  `serve` also exits 2 when the relay fails.
- If a send has an `unknown` result, the relay may have the event. Do not
  resend it automatically.

## Roadmap

| Step | Commands | Done when |
|---|---|---|
| 1a. Filter input (next) | `req` | Repeated nak filter flags produce exact expected wire filters. Exclude `--search`, pagination, discovery, signing and larger messages. |
| 1b. Output and pipes | `req`, `verify` | Plain signed events pipe into `verify`; `--json` retains source and relay evidence. Test duplicates, empty and partial reads, and failed output. |
| 1c. Addresses and errors | `req`, `verify`, `--version` | Named relay addresses, `--bare`, final errors and exit codes match command design. Refuse invalid input before contact. Larger messages wait for an SDK total-size limit. |
| 2. Full reads | `req --stream`, `req --paginate`, `help` | Live reads work on any relay and keep checkpoints. `req` takes filters on stdin and dates in words. `kili help` covers shared subjects. |
| 3. Write | `key`, `event` | You can create a key, sign, preview with `--dry-run` and send to a named relay. |
| 4. Test locally | `serve` | You can start a relay, sign, send and read back with no network. |
| First release | | You can install a prebuilt binary without Rust. |
| 5. Inspect | `encode`, `decode`, `filter` | They accept and print what nak does. |
| 6. Look up | `fetch`, `profile`, `relays`, `outbox list`, `relay`, `count` | An nevent or a name is enough to find an event or a user. `req` accepts names, and `req` and `event` accept `--outbox`. `count`, names and `relay` need Applecider support first. |
| 7. Post | `publish` | You can post or reply from text, and Kili shows the relays it picks. |
| 8. More of nak | Remote signers, relay login, encryption, sync | Someone needs them. See the [nak map](docs/NAK.md#next-group). |

For every step:

- Ship help, tests and the matching [nak recipes](docs/NAK.md#recipes).
- Give a new agent only `kili --help` and a task. Fix what it guesses wrong.
- Remove the commands it replaces, as listed below. A nak name returns only with
  nak's meaning.

| Step | Removes | Use instead |
|---|---|---|
| 1 | Today's `fetch`, `filter` and `count` | `req`, `req --bare`, and `req` piped to `wc -l` |
| 2 | `req --live` | `req --stream` |
| 3 | Today's `publish`, and `draft` for plain events | `event`, and `event --no-sign` |
| 5 | `id`, except `id preview` | `encode` and `decode` |
| 6 | `id preview` | `fetch` |
| 7 | `draft reply`, `draft reaction` and `draft repost` | `publish` and `event` |

Releases before 1.0 can change commands. The release notes list each change.

`schedule` stays as it is until the first release.

## Documentation

| Page | Use it for |
|---|---|
| [Product direction](docs/PRODUCT.md) | Who Kili is for and the rules it follows |
| [nak map](docs/NAK.md) | Every nak command and flag compared with Kili |
| [Command design](docs/UX.md) | Target output, errors, help and exit codes |
| [Architecture](docs/ARCHITECTURE.md) | How Kili is built and what is changing |
| [Checks](docs/testing.md) | Running the tests |
| [Releases](docs/RELEASING.md) | Building and publishing a release |
| [Working on Kili](AGENTS.md) | Rules for contributors |

The command pages linked under [What works](#what-works) describe current
behavior. Each changes with its command.
