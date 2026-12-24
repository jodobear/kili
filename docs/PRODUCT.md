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
   command names it. The clock also checks incoming event timestamps and scheduled execution
   windows. Offline drafts use caller-supplied timestamps.

## Command compatibility

The [README](../README.md#what-works) describes shipped commands. The
[nak map](NAK.md) records compatibility differences; [command design](UX.md)
defines the target. A familiar nak spelling must retain its meaning or refuse
explicitly. Planned behavior is not a claim about the current binary.

## Not goals

- Every nak command. Start with reading, writing and inspecting events. Add
  specialised commands when someone needs one.
- A feed reader. That is [Pipsqueak](https://github.com/jodobear/pipsqueak).
- Our own cryptography. Use maintained libraries and existing signers.

## Acceptance

Test the matching nak recipe, pipes, partial failures and cleanup through the real
binary. Give fresh developers only published help and record their first wrong
turn. Keep performance claims tied to a workload and measured revision.

The [roadmap](../README.md#roadmap) owns sequencing and exclusions.
[Architecture](ARCHITECTURE.md) assigns implementation ownership.
