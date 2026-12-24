# nak map

Compatibility snapshot and migration map. Compared nak
[`36ae98e`](https://github.com/fiatjaf/nak/tree/36ae98eab3a7d1ff6889263ebfb2d551ed55ac29)
(15 December 2026) with Kili `72f5e2d` on Linux, using local relays.
The “today” columns describe that comparison snapshot, not a continuously
updated command reference. Use the [README](../README.md#what-works) and command
guides for shipped behavior. See [product direction](PRODUCT.md) for the rules
behind these choices.

Update the pinned revision and this page together. Check nak's command list in
`main.go` and rerun the recipes.

## Commands

nak has 36 top-level commands.

### First group

| nak | What it does | Kili today | Work |
|---|---|---|---|
| `req` | Build a filter, print it, or read from relays | **Different.** Needs one author, one kind, a limit and a timeout. Wraps events in records. | Accept nak's flags. Print plain events. `--live` becomes `--stream`. |
| `event` | Build, sign, print and send any event | **Missing.** `draft` builds a few unsigned types. `publish` sends a signed event. | Add. Replaces today's `publish` and plain `draft`. |
| `fetch` | Look up an nevent, naddr, nprofile, npub, NIP-05 name or web address | **Different.** Queries by author and kind. | Take nak's meaning. The old query moves to `req`. |
| `filter` | Show events that match a filter | **Different.** Prints a filter. | Take nak's meaning. Printing is `req --bare`. |
| `count` | Ask relays for a count (NIP-45) | **Different.** Downloads events and counts them. | Take nak's meaning. |
| `encode`, `decode` | Convert identifiers | **Renamed.** `id` handles public ones. No NIP-05 or event JSON input. | Use nak's names. Drop `id`. |
| `key` | Generate, derive, encrypt and decrypt keys | **Missing.** | Add generate, public, encrypt, decrypt and validate first. |
| `verify` | Check IDs and signatures. Silent when valid. | **Close.** Prints a record per event and needs `--jsonl` for more than one. | Match nak. Records move to `--json`. |
| `publish` | Post a note from text to the right relays | **Different.** Sends a signed event to local relays. | Take nak's meaning. |
| `profile` | Show a readable profile | **Different.** Prints the signed event. | Match nak, including `--name` and `--metadata`. |
| `relays`, `outbox list` | List a user's relays | **Missing.** | Add, without nak's saved hints database. |
| `relay` | Show a relay's information document | **Missing.** | Add. |
| `serve` | Run an in-memory relay on port 10547 | **Different.** Only replays a script. | Add nak's relay as the default. Keep `--scenario`. |

### Next group

`bunker`, `encrypt`, `decrypt`, `gift`, `sync`, `curl`, `admin`, `kind`,
`validate`, `nip` and `mcp`. None exist in Kili. Using a remote signer comes
before running one. An agent with a shell can use the CLI, so `mcp` waits until
the first group is stable.

### When someone asks

`blossom`, `group`, `git`, `nsite`, `spell`, `dekey`, `fs`, `software`,
`podcast` and `pakrr`. Until then Kili names nak as the tool that has them.

### Only in Kili

`schedule`, `thread inspect`, `serve --scenario`, and saved live reads with
`--checkpoint-in` and `--checkpoint-out`.

## Flags for the first group

| nak | Kili today | Work |
|---|---|---|
| `-a`, `-k`, `-i`, `-t`, `-e`, `-p`, `-d`, `-h`, repeated | `--author`, `--kind`, and one `--tag NAME VALUE` except on `req` | Match nak, including `-t name=value` |
| `-l` applies to each relay | `--limit` is required and applies to the total | Match nak, then merge duplicates |
| `-s`, `-u` | Dates only on some commands, seconds only. | Match nak, including dates such as `2 hours ago` |
| Public keys as hex, npub, nprofile or NIP-05 | Lowercase hex only | Match nak. NIP-05 names come in step 6. |
| `nos.lol`, `localhost:10547`, any path or port | `ws://127.0.0.1:PORT/`, or `--public-read wss://host/` | Match nak |
| Filter or partial event on stdin | Not accepted | Match nak |
| `--stream`, `--bare`, `--paginate`, `--outbox` | `--live` only | Match nak |
| `--jq`, `--jq-raw`, `--references` | Not accepted | Later. `jq` works on plain output. |
| `--sec`, `NOSTR_SECRET_KEY`, ncryptsec, bunker URL | None | Match nak, except for the default key. Bunker URLs come in step 8. |
| `--auth` | None | Match nak in step 8 |
| `--search` | None | Refuse until Applecider supports it |
| `--confirm`, `--nevent`, `--pow`, `--no-sign` | `draft` is always unsigned | Match nak |
| `-h` adds an `h` tag filter. `--help` shows help. | `-h` works only on its own and shows the main help | Follow nak after a command name |

## Recipes

These come from nak's README. "Today" is the closest Kili command.

| Task | nak | Kili today |
|---|---|---|
| Read a hashtag from three relays | `req -k 1 -t t=gm -l 2 A B C` | `fetch --tag t gm`, but only with an author |
| Print note text | `req ... \| jq .content` | `req ... \| jq 'select(.type=="event").event.content'` |
| Find an event by ID | `req -i ID A` | Not possible |
| Look up an nevent | `fetch nevent1...` | `id preview` prints the filter, but no command accepts it |
| Sign and send a note | `event --sec KEY -c 'good morning' A B` | Sign elsewhere, then `publish` to a local relay only |
| Copy an event to other relays | `req -i ID A \| event B C` | Not possible |
| Check an event | `verify < event.json` | Same |
| Convert note to nevent with a relay | `decode note1... \| jq -r .id \| encode nevent -r A` | `id hex`, then `id nevent ID --relay A` |
| Show a profile | `profile NAME@HOST` | `profile --author HEX --timeout-ms 5000 --public-read A` |
| Reply to a note | `publish --reply nevent1... "I agree"` | `draft reply` from saved files, unsigned |
| Run a test relay | `serve` | `serve --scenario FILE`, scripted only |
| Download a long history | `req -l 50000 --paginate A` | Limit is 1000 |

## Differences we want

Each row started from a case we ran. Keep the list short.

| Case | nak | Kili |
|---|---|---|
| Read from two relays, one refuses the connection | Prints the events, logs the refusal to stderr and exits 0 | Print the events, name the failed relay and exit 5 |
| Repeat one read of 20 events from two relays 15 times | Prints 14 different orders | Print newest first, then by ID. Always the same. |
| Look up a user after earlier commands | Saves relay hints and events under `~/.config/nak` and uses them later | Keep no state unless asked |
| Relay sends one event, then goes quiet | Stops after about 7 seconds and exits 0 with no message | Print the event, say the relay timed out and exit 5 |
| Send to two relays, one refuses the connection | Logs the refusal while connecting, sends to the other and exits 0 | Report a result for each relay and exit 5 |
| Relay receives an event but never answers | Says `failed: publish: context deadline exceeded` | Say the result is unknown. Do not suggest resending. |
| Sign with no key given | Uses a key derived from the machine | Refuse, and show how to supply or generate a key |
| `event A` with no content | Signs and sends "hello from the nostr army knife" | Refuse a kind 1 event with no content |
| `event -c hi` while stdin is open but empty | Waits with no message. We stopped it after 4 seconds. | Say on stderr that it is waiting for input |
| `count -k 1 A` in a script | Prints the count to stderr. Stdout is empty. | Print the count on stdout |
| Read a 70 kB event and a small one | Prints both | Print both. Today Kili loses both, because it stops at 64 KiB. |
| Mistyped flag | Prints the full help on stdout, 4.9 kB for `req` | Print one line and a suggestion on stderr. Exit 2. |
| `-k note` | Picks a close match that can change between runs. We got 11111. | Accept exact names only. List close matches. |
| Start `serve` from a script | Prints the address to stderr | Print the address on stdout once it accepts connections |
| `--no-verify` | Skips signature checks | Refuse. Kili always verifies. |

## SDK capability snapshot

This table records the earlier `a9af85d` investigation. The application now pins
`22872545f7f987000586c97e7a74effe40296c75` with `nip19`; the shared CI tooling has
its own revision. Recheck a missing capability against the application pin before
planning its implementation.

| Need | Historical state at `a9af85d` |
|---|---|
| Read and send on any relay address | Available through `WebSocketRelayFactory` |
| Optional and repeated filter fields | Available, except NIP-50 `search` |
| Send without automatic retry, with per-relay results | Available |
| Choose relays from a NIP-65 list | Available from stored events. Fetching the list is up to the caller. |
| Ask for a count | Checks the count payload. Cannot send the request or receive the reply. |
| Limit a read by total size | Missing. Limits the number of events only. |
| Keep discovered relays to public addresses | Available for reads from `wss://host/`. Missing for ports, paths and sends. |
| Look up a NIP-05 name or a relay document (NIP-11) | Missing |
| Log in to a relay (NIP-42) | Missing |
| Sync with negentropy (NIP-77) | Missing |

Signing, key encryption, proof of work and message encryption come from the
`nostr` crate Kili already uses, with more of its features enabled. Raise an
Applecider issue when a Kili step reaches one of the missing rows.
