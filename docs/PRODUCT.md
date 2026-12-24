# Kili product direction

Kili is a development tool for Nostr, for coding agents and for people. It
should be the cheap, direct and predictable way to read, build, sign, send and
test Nostr events from a command line.

It is a Rust port of [nak](https://github.com/fiatjaf/nak) built on
[Applecider](https://github.com/jodobear/applecider). People who know nak
should be able to use Kili without relearning it.

- **Cheap.** One binary, no setup, no account and no background process. One
  command per task, short errors and no output nobody asked for.
- **Direct.** The obvious command works the first time. If it doesn't, the error
  says what to type. Full help is one command away.
- **Fast.** Quick enough to run after every edit.
- **Predictable.** The same command against the same relay answers prints the
  same bytes and exits with the same code.

This page sets the direction. The [README](../README.md) says what works today.

## Who it is for

1. **Coding agents and scripts.** They need predictable output, exit codes they
   can branch on, and errors that say what to type next. They cannot answer a
   prompt or notice a warning scrolling past.
2. **People building on Nostr.** Client and relay developers who want to check
   an event, reproduce a bug or try an idea in one line.

When the two conflict, keep the shared default and add a flag for the other.

## Rules

1. **The same spelling does the same thing.** A nak command that Kili accepts
   does what nak does. If Kili cannot do that, it refuses and says why. It
   never gives a different meaning to a familiar command.
2. **Change nak only for a reason.** Each difference fixes a wrong result, a
   hidden failure or a trap for agents. List it in the
   [nak map](NAK.md#differences-we-want) with the case that shows the problem.
3. **Report what happened at each relay.** Keep events from working relays when
   another fails. Say which relay failed and how. Call a send without a reply
   unknown, never failed or delivered.
4. **Naming a relay is permission to use it.** `kili req ... nos.lol` needs no
   second flag. Kili says when it adds relays the user did not name. Scheduled
   jobs still need their own authorization.
5. **Never sign by surprise.** Kili signs only with a key or signer the user
   chose. It never prints a secret key unless the command exists to do that.
6. **Pipes work.** Any command that prints events prints what the next command
   reads.
7. **No hidden input.** Results depend on the command, stdin, named environment
   variables and relay replies. Kili does not read or write a cache unless the
   command names it. The clock only dates new events and relative dates.

## Where the current commands stand

The first commands gave Applecider a real consumer. They were not a decision
about the final interface. Change them where they break the rules above. There
is no published release, so no aliases or migration period are needed. Releases
before 1.0 can still change commands and must say so in their notes. Remove an
old command when `req` or `event` replaces it. Its name returns only with nak's
meaning.

| Keep | Change |
|---|---|
| Event verification and per-relay results | Required author, kind, limit and timeout on every read |
| Accepted, rejected, unsent and unknown sends | `fetch`, `filter`, `count` and `publish` meaning something else than in nak |
| Scheduled jobs that need fresh authorization for each run and never resend an uncertain event | `--public-read` before every public relay |
| Offline thread checks and saved reads | Loopback-only sending and no signing |
| Scripted relay for replaying failures | No plain relay to test against |

Move the kept parts under nak's names where one exists. `schedule`, `thread`
and scripted `serve` have no nak equivalent and stay.

## What Kili adds to nak

- An exit code that separates complete, partial and failed work.
- `--json` on every command, with a record per relay and one error format.
- Help that covers the whole tool, with every example tested.
- `--dry-run` on anything that sends. It prints the event and the relays.
- Scheduled sends, offline thread checks, resumable live reads and a relay that
  replays failures from a script.

[Command design](UX.md) has the details.

## Not goals

- Every nak command. Start with reading, writing and inspecting events. Add
  specialised commands when someone needs one.
- A feed reader. That is [Pipsqueak](https://github.com/jodobear/pipsqueak).
- Our own cryptography. Use maintained libraries and existing signers.

## How we know it works

- The [nak recipes](NAK.md#recipes) run unchanged with `kili` in place of `nak`.
  Any exception appears in the list of differences.
- An agent given only `kili --help` completes a read, a signed send and a
  recovery from one dead relay without a wrong guess.
- A nak user completes the same tasks without opening the docs.
- Fifteen identical reads from the same two relays print identical output.
- A developer can start a relay, sign, send, read back and check an event with no
  network, no key of their own and no other tool.
- We record commands, output bytes and wrong guesses for each trial task. A change
  that raises them needs a reason.
- Every failure case in the nak map has a test that runs the real binary.

## Order of work

The [roadmap](../README.md#roadmap) lists the steps. They follow one idea: finish
the loop of reading, signing, sending and testing before anything else.

- `req` comes first because the other commands reuse its flags, errors and output.
- `key`, `event` and `serve` come next. A developer can then work offline.
- The first release follows, so nobody has to build Kili to use it.
- `verify` comes with `req`, so the output of one pipes into the other.
- `id` already works, so matching nak's names there can wait.
- `count` waits for Applecider to send the request.
- `schedule` gets no new features before the first release.

[Architecture](ARCHITECTURE.md) says what belongs in Applecider and what belongs
in Kili.
