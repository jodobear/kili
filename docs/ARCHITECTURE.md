# Architecture

How Kili is built, and what changes as commands move to nak's behavior. See
[product direction](PRODUCT.md) for why and [command design](UX.md) for the
target behavior.

## One command, one path

```text
arguments and stdin -> command -> relays or local work -> results -> stdout, stderr, exit code
```

Kili runs one command and exits. It has no background process, shared state or
plugin system.

## Who owns what

| Applecider | Kili |
|---|---|
| Relay connections, subscriptions and time limits | Flags, stdin and relay names |
| Event verification, duplicates and ordering | Which relays to contact |
| Results from each relay | Output, errors and exit codes |
| Rules other applications would repeat | Keys, and when to sign |

Kili uses Applecider's public API only. If a command needs a missing protocol
feature, add it to Applecider first. Cryptography comes from the `nostr` crate.

## Parts

| Part | Today | Target |
|---|---|---|
| Arguments | Parsed by hand in `args.rs`, `finite.rs`, `offline.rs`, `pointers.rs`, `conversation.rs` and `schedule.rs` | One `clap` definition per command |
| Help | Static text in `help.rs`, separate from the parser | Flag help comes from the definition. `help.rs` keeps examples and shared subjects. |
| Errors | Mostly fixed strings, with no code or suggestion | One error type with `code`, `message` and `try` |
| Output | JSON built in each command. `verify` and `publish` write through `live.rs`. | One writer for plain, `--json` and `-q` |
| Exit codes | Chosen in each command | Worked out in one place from the relay results |
| Relay setup | The same connection settings in `main.rs`, `live.rs` and `publish.rs` | One function |
| Relay names | Exact loopback or `--public-read` addresses | One function that accepts what nak accepts |

## Decisions

| Decision | Reason |
|---|---|
| Use `clap` for arguments | A trial handled `-h` as a tag filter, repeated flags, grouped help and "did you mean" in 2 ms per run. The current parser cannot name the flag it rejects. |
| Raise the read message limit from 64 KiB to 1 MiB | One 70 kB event ended the read from a local relay and lost a small event with it. nak printed both. |
| Use `WebSocketRelayFactory` for reads | It accepts any relay address. The current factory needs a grant for each public relay. |
| Contact relays found in events or codes only at public addresses | An nevent from a stranger could otherwise point Kili at a private network. Relays the user names have no such limit. |
| Keep each read in memory, up to 8,192 events | Kili needs all events to merge and sort them. Past the limit it says the result is incomplete and exits 5. |
| Share one send path between `event`, `publish` and `schedule` | An unknown result must mean the same thing everywhere, and nothing resends. |

## Changing a command

1. Move one command at a time. Build a shared part when that command needs it.
2. Remove the old parser, help text and output in the same change.
3. Leave `schedule` as it is. It moves to the shared parts last.
