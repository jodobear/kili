# Changelog

## [Unreleased]

## [0.1.0]

Use `kili` for the package and executable. Replace `applecider-cli` in scripts
and update checks for the `kili:` diagnostic prefix. Existing JSONL results,
scheduled jobs and version 1 store checkpoints keep their formats.

- Use `id` to convert public keys and event IDs or inspect public pointers.
  Extended pointers accept up to 1023 encoded bytes and eight relay hints.
  Hints never authorize connections.
- Build offline filters with `filter`. Use `fetch`, `count` and `profile` for
  bounded reads. Counts cover distinct verified IDs after selection. Check
  relay records and exit status for partial results. A profile reports the
  current version even when its metadata is unreadable.
- Prepare unsigned replies, reactions and reposts with `draft`. Inspect local
  parent chains with `thread inspect`. Supply signed target files and explicit
  author and time. A signed EVENT frame must fit 65536 bytes. Scheduled input
  has a separate 65536-byte limit.
- Use `serve --scenario PATH` for scripted loopback tests. Reads and publication
  require explicit loopback destinations. Restoring a checkpoint or scheduled
  job grants no authority. A missing acknowledgement leaves delivery uncertain.
  Do not automatically resend.

Build with Rust 1.100.1 on Linux x86-64 GNU. This version targets
`x86_64-unknown-linux-gnu` and uses the exact Applecider revision in Cargo.lock.
No public relay access or key custody.
