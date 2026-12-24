# Checks

Rust 1.100.1. Initial dependency cache: `cargo fetch --locked`.
Offline checks:

```sh
cargo fmt --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline --all-targets
cargo build --locked --offline
```

Use two build jobs and a separate target per checkout. Record revisions and
results for independent review. Require complete exact-head CI before merge.
See [workflow policy](../.github/workflows/ci.yml) for selection and reuse rules.

## CI tooling

```sh
python3 -IB dev/shared/pin.py
python3 -B dev/test-passed-pr.py
python3 -OB dev/test-passed-pr.py
```

Shared tooling is pinned separately from the SDK. Update with a reviewed
Applecider `dev/export-shared REV CONSUMER`; repeat with `--check`. Commit the
complete export. Preserve local edits before rollback. CI uses committed copies.

## Product checks

For a focused Rust check, use `cargo test --locked --offline --test TARGET`:

| Area | Target |
|---|---|
| Finite reads and help | `process` |
| Identifiers, drafts and threads | `offline_process` |
| Live reads / checkpoints | `live_process` / `checkpoint_process` |
| Verification / publication | `verify_process` / `publish_process` |
| Schedule storage | `schedule_process`, `schedule_storage` |
| Scheduled execution | `schedule_run_process`, `schedule_run_controls` |
| Deferred signing | `deferred_process` |

Additional gates:

```sh
cargo test --locked --offline --bin kili schedule::
cargo test --locked --offline --bin kili deferred::
CLI_UNDER_TEST="$PWD/target/debug/kili" python3 -B dev/test-schedule-host.py
dev/check-g4-suite
```

Build before the host check; do not run it with `-O`. Native process tests use
Cargo-selected binaries. Check platform cfgs before claiming coverage.

## Test maintenance

- Independent expectations; no changes to frozen assertions merely to pass.
- Preserve exact grants, events, deadlines and recovered state. No retry of
  consumed jobs or uncertain sends. Cached events never authorize contacts.
- Use receipts/barriers, not sleeps. Keep timeout failures even after cleanup.
  Reap owned children, join workers and drain output before listener-refusal checks.
  Never signal reaped PIDs; timeout/resource errors do not prove closure.
- Follow [descriptor-lease rules](../src/process_test.rs) for child startup,
  listener retirement and fixed-time pipes. Close pipe writers before lease release.
- Require named, nonzero passes. Use fresh processes for crash recovery and
  disposable targets for mutations. Injection proves only the injected condition.
  Preserve failed attempts separately; require independent review.

## Frozen G4

`dev/check-g4-suite` requires a fresh default CLI and exactly 47 listed/passing
cases, none skipped or filtered. It supplies private job state and checks binary
identity. `dev/check-g4` runs serial native checks first, then the same gate.
No prebuilt substitute, relaxed oracle or production fault flags.

Create `$HOME/.cache/tmp` before running. Use external supervision for abnormal
process-group cleanup; filesystem calls have no hard time bound. Loopback checks
make no public-network, cross-platform, power-loss or performance guarantee.

## SDK replay

Use reviewed code only: replay executes consumer code with access to local
sources. Keep revisions, argv, environment and full suite results privately.
Record failed attempts separately; a retry never erases a failure.

Commit CLI changes first. The [runner](../dev/check-sdk) archives CLI HEAD and a
local SDK commit. Set `SDK_CANDIDATE` to the reviewed SDK's full SHA. Run the
pin first, then the candidate.

```sh
dev/check-sdk ../rustic-applesauce 22872545f7f987000586c97e7a74effe40296c75
dev/check-sdk ../rustic-applesauce "$SDK_CANDIDATE"
```

- Archive committed CLI + exact SDK revision; preserve features and lock scope.
- Enabled `nip19`: verify archive identities, direct SDK edge and shared bech32;
  compare full `SDK_NIP19` resolve and committed lock across both arms.
- Cache selected-target dependencies first. Runner uses pinned Rust, two jobs and
  isolated temporary targets. Save output before automatic archive cleanup.
- Require identical suite names/outcomes, nonzero passes and fresh G4. Mocks do
  not establish SDK compatibility.

Run [mock controls](../dev/test-check-sdk.py) separately. No SDK checkout,
build or network required.

```sh
python3 -B dev/test-check-sdk.py
python3 -O -B dev/test-check-sdk.py
```

CI runs both control modes separately from native and G4. Empty, failed or
ignored-only suites refuse; ignored helpers may accompany passing tests.

## CLI and scripted relay

After building, run CLI and scripted relay as separate processes from one binary:

```sh
CLI_BIN="$PWD/target/debug/kili"
CLI_SHA=$(sha256sum "$CLI_BIN" | cut -d ' ' -f1)
work=$(mktemp -d "$HOME/.cache/tmp/embedded.XXXXXXXX")
dev/check-relay --cli "$CLI_BIN" --cli-sha256 "$CLI_SHA" --embedded \
  --scenario "$PWD/relay/scenarios/read.json" --out "$work/read"
dev/check-publish --cli "$CLI_BIN" --cli-sha256 "$CLI_SHA" --embedded \
  --out "$work/publish"
```

To check another relay binary, replace `--embedded` with
`--relay PATH --relay-sha256 SHA`. Both modes use the same checks.

Use trusted binaries and the committed scenario. Runners check hashes before
launch, use Python standard library only, and make no public contacts.

```sh
export TMPDIR="$HOME/.cache/tmp" TMP="$HOME/.cache/tmp" TEMP="$HOME/.cache/tmp"
python3 -B dev/test-check-relay.py
python3 -B dev/test-check-publish.py
```

| Requirement | Value |
|---|---|
| Output | New directory below `$HOME/.cache/tmp`; transcripts, argv, exits, cleanup and `summary.json` retained |
| Focused case | `--case interrupted`; clean control `--case empty` |
| Ready / CLI exit / relay stop | 4 s / 8 s / 3 s |
| Stream cap | 1 MiB per stdout/stderr stream |
| Success | Exact signed fields, sources and relay outcomes; relay exit 0, children reaped and listener refuses connection |
| Failure | Deadline/output limit remains failed even if cleanup succeeds |

Scripted relay cannot emit CLOSED; native process tests cover it. These runners
establish owned IPv4 loopback handoff, not public-network or cross-platform behavior.
