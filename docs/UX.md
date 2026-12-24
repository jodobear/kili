# Command design

How Kili should read, print and fail. This is the target, not current behavior.
See the [README](../README.md) for what runs today and the [nak map](NAK.md)
for each command.

## The development loop

This is the main job. It needs no network, account or setup.

```sh
kili serve --events seed.jsonl &
kili event --sec 01 --ts 1700000000 -c hello localhost:10547
kili req -k 1 -l 5 localhost:10547 | kili verify
```

`serve` prints its address on stdout once it accepts connections, so a script
knows when to start. A fixed key and `--ts` give the same event ID every time.
When a failure needs replaying, `serve --scenario FILE` sends the same replies,
delays and disconnects again.

## Start from nak

Keep nak's command names, flags, short flags, argument order and plain event
output. The examples below differ from nak only where they say so.

```sh
kili req -k 1 -a npub1... -l 5 nos.lol relay.damus.io
kili req -k 1 -t t=gm --since '2 hours ago' --stream nos.lol
kili req -i "$ID" nos.lol | kili event offchain.pub
kili event -c 'good morning' -t t=gm nos.lol
kili fetch nevent1...
```

With no relay, `req` prints the request and `event` prints the signed event.
`req --bare` prints the filter alone. `-l` applies to each relay, so `-l 5` with
two relays can print 10 events.

## Input

- Accept hex, npub, nprofile and `name@host` wherever a public key goes. Accept
  hex, note and nevent wherever an event ID goes. Strip a leading `nostr:`.
- Accept `nos.lol` as `wss://nos.lol`. Use `ws://` for localhost and loopback
  addresses. A trailing slash never matters.
- Accept Unix seconds or a date in words.
- Take the same thing as an argument or on stdin.
- If stdin is open but empty after one second, say on stderr that Kili is waiting
  for input and how to skip it. nak waits with no message, which looks like a hang
  when a script or an agent leaves stdin open.
- Default to a 5 second limit per relay. `--timeout 30s` changes it. `--stream`
  has no limit once stored events have arrived.

## Output

Stdout carries results. Stderr carries everything else.

| Mode | Stdout | Stderr |
|---|---|---|
| Default | One plain event per line, as in nak | One line per relay |
| `--json` | Typed records: each event with its sources, then one record per relay | One JSON object per error |
| `-q` | Unchanged | Nothing |

`--json` keeps the record format Kili uses now. Use color and changing lines
only when stderr is a terminal. Escape control characters in relay text.

A read where one relay stops answering:

```text
$ kili req -k 1 -l 2 nos.lol slow.example
{"id":"...","pubkey":"...","created_at":1798121429,"kind":1,"tags":[],"content":"gm","sig":"..."}
{"id":"...","pubkey":"...","created_at":1798121428,"kind":1,"tags":[],"content":"hello","sig":"..."}
nos.lol: 2 events
slow.example: timed out after 5s
$ echo $?
5
```

## Same input, same output

- `req` and `fetch` wait for every relay, merge duplicates, then print newest
  first with ties by ID. The first line waits for the slowest relay, up to the
  time limit. `--stream` prints events as they arrive instead.
  `--paginate` merges and sorts within each page.
- `--json` lists relays in the order given and keys in a fixed order.
- Kind names and defaults come from the binary. Kili never downloads them.
- Commands that build events use the current time. `--ts` fixes it.
- No config file and no saved relay hints. Add either only behind a flag.

## Keep it cheap

An agent pays for every byte it reads and every call it repeats.

- Print nothing to stdout except results. Never add banners or progress there.
- Keep an error under 200 bytes. Never answer a mistake with help text.
- Give every read an end. A time limit applies without being asked for.
- Show how to select fields with `jq`. In a 20 event read, full events took
  6,911 bytes and their text took 71.

## Keep it fast

A slow tool breaks the edit and check loop. A release build of Kili read 20
events from a local relay in 7 ms. nak took 147 ms, mostly spent starting up.
Those are medians of 25 runs on one Linux machine, and Kili does less today.

- Keep a local read or send under 20 ms and an offline command under 10 ms.
- Fail at once when a relay refuses the connection. Only silence waits.
- On a terminal, show which relays are still pending after one second.

## Help

Help should answer the question without a web search. Errors stay short because
help is good.

| Ask | Get |
|---|---|
| `kili` or `kili --help` | What Kili does, commands grouped by task, and three examples |
| `kili req --help` | Everything about `req`: common examples, every flag with its accepted values and default, output, exit codes and mistakes to avoid |
| `kili help relays`, `keys`, `output` or `errors` | One subject that several commands share |
| `kili help all` | The whole manual as plain text, for an agent to read once |

- Put examples first. Make each one ready to paste, and run them all in tests.
- Group flags by purpose and list common ones first, as nak does.
- Write flag help once, in the code that parses it, so help cannot disagree with
  the command.
- Explain Nostr terms in a few words where they first appear.

## Exit codes

| Code | Meaning | What a script can do |
|---|---|---|
| 0 | Every relay and input line succeeded. An empty result counts. | Continue |
| 1 | The work failed. For a send, no relay accepted it and no result is unknown. | Read stderr |
| 2 | Bad command line. Nothing was contacted or sent. | Fix the command |
| 3 | No relay could be reached, as in nak | Try other relays |
| 5 | Incomplete. A relay or input line failed, or a send has an unknown result. Stdout is valid. | Use the output. Without `-q`, stderr names what failed. `--json` always lists each relay. Never rerun a send to find out. |

Use 3 when no relay could be reached. Use 1 when Kili reached a relay but every
relay failed, with no output and no unknown send. Use 5 for anything in between.
For input lines, use 1 when every line failed and 5 when only some did.

nak also uses 4 for a bad relay address and 123 for a bad input line. Kili uses
2 for a bad address, and 1 or 5 for bad input lines. A partial read exits 0 in nak, so a script that uses `set -e` may stop
where it did not before.

## Errors

Every error has the same three parts, in every command.

| Part | Purpose |
|---|---|
| `code` | A fixed name to match on, such as `unknown-flag` or `relay-timeout` |
| `message` | What went wrong, with the value that caused it. Wording can change. |
| `try` | What to type next. Left out when there is no useful answer. |

```text
$ kili req --kindd 1 nos.lol
kili: unknown flag --kindd [unknown-flag]
try: --kind

$ kili event -c hello nos.lol
kili: no signing key [no-key]
try: set NOSTR_SECRET_KEY, or run kili key generate

$ kili event --json -c hello nos.lol
{"type":"error","code":"no-key","message":"no signing key","try":"set NOSTR_SECRET_KEY, or run kili key generate"}
```

Errors go to stderr in both forms. Check the whole command line before contacting
a relay, and report the first mistake. `kili help errors`
lists the codes.

## Sending

`--dry-run` prints the signed event on stdout and the relays on stderr, then
stops. Report each relay in one of four words.

| Word | Meaning |
|---|---|
| accepted | The relay said yes |
| rejected | The relay said no. Show its reason. |
| unsent | The event never left. Sending again is safe. |
| unknown | The event may have arrived. Look it up by ID. Kili never suggests resending. |

Kili never resends on its own. With `--outbox`, or in `publish`, list the added
relays and why each was chosen before sending.

## Keys

Accept what nak accepts: `NOSTR_SECRET_KEY`, `--sec` with hex, nsec or
ncryptsec, and a password prompt. Bunker URLs come with remote signers in step 8
of the [roadmap](../README.md#roadmap). Differences from nak:

- No default key.
- Show the environment variable first in help. A key passed with
  `--sec` stays in shell history and is visible to other processes.
- Never include a secret in an error, a report or a dry run.

## For agents

- Never prompt unless a terminal is attached. Fail with exit code 2 and name the
  flag that supplies the answer.
- `--json` works on every command and always means the same thing.
- Text from relays is untrusted. Keep it in JSON strings, never in our own
  sentences.

## Check a change

1. Run the matching [nak recipe](NAK.md#recipes) with both tools. Explain any
   difference.
2. Pipe the output into the next command.
3. Repeat with one dead relay, one silent relay and one that rejects.
4. Mistype a flag. Can you fix it from the message alone?
5. Run without a terminal and with stdin closed. Does it finish without waiting?
6. Run it 15 times against the same relays. Is the output identical?
7. Count the commands and output bytes for the task. Did either grow?

## Not now

Leave these out until someone hits a problem they would solve: a config file,
an interactive mode, plugins, output formats besides plain and `--json`, a
machine-readable command list and an MCP server.
