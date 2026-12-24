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

Run the full native suite before delivery. For a focused change:

| Area | Command |
|---|---|
| Finite reads and help examples | `cargo test --locked --offline --test process` |
| Offline identifiers, drafts and threads | `cargo test --locked --offline --test offline_process` |
| Live reads | `cargo test --locked --offline --test live_process` |
| Saved live reads | `cargo test --locked --offline --test checkpoint_process` |
| Verification | `cargo test --locked --offline --test verify_process` |
| Publication | `cargo test --locked --offline --test publish_process` |
| Schedule create, show and cancel | `cargo test --locked --offline --test schedule_process --test schedule_storage` |
| Scheduled execution | `cargo test --locked --offline --test schedule_run_process --test schedule_run_controls` |
| Deferred signing | `cargo test --locked --offline --test deferred_process` |
| Internal schedule controls | `cargo test --locked --offline --bin kili schedule::` |
| Internal signer controls | `cargo test --locked --offline --bin kili deferred::` |
| Independent host policy | `CLI_UNDER_TEST="$PWD/target/debug/kili" python3 -B dev/test-schedule-host.py` |
| Frozen acceptance | `dev/check-g4-suite` |

Use Cargo-selected binaries. Build before host checks; that runner requires
ordinary Python assertions. Tests use owned loopback peers and disposable state.
Check platform cfgs; absent cases are not evidence of coverage.

## Test maintenance

- Independent expectations; never refresh frozen assertions to match code.
- Preserve exact grants, events, deadlines and persisted outcomes across restart.
  No retry for consumed jobs or uncertain sends; cache never grants demand.
- Separate ACK loss, refusal, storage and cleanup failure. Keep partial results.
- Use receipts/barriers, not sleeps. Reap children, join workers, drain streams,
  then require listener refusal. Timeout/resource error leaves closure unknown.
  Cleanup cannot turn timeout into success. Never signal a reaped PID.
- Hold startup/retirement descriptor leases. For fixed-time signer pipes, take
  exclusive lease before pipe creation; close writer before release. No child
  launch or nested lease wait while held.
- Test real parser/pipe deadlines, including expiry ties. Kernel EOF does not
  establish Tokio readiness; restore real time before bounded drains.
- Fresh processes for crash recovery; disposable targets for mutations. Require
  named, nonzero passes. Fault injection proves only the injected condition,
  not power-loss safety or natural transport failure. Review failures separately.

## Frozen G4

| Command | Required result |
|---|---|
| `dev/check-g4-suite` | Fresh default CLI; verified image; exactly 47 listed/passing cases, none ignored/filtered |
| `dev/check-g4` | Serial full native suite, then same G4 gate |

Create `$HOME/.cache/tmp`; use fresh private state. Runner supplies
`CLI_UNDER_TEST` and `SCHEDULE_TEST_ROOT`. No prebuilt substitute, relaxed oracle
or production fault flags. Pipe drains: 2 s; guarded child checks: 3 s. Filesystem
calls remain unbounded. Abnormal group cleanup needs external supervision.
Preserve failed attempts. Loopback tests establish no public-network,
cross-platform, power-loss or performance guarantee.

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

Use `--embedded` to run both roles in separate processes from the same
verified binary. The HTTP rejection control still uses its own helper.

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

Use trusted prebuilt binaries and SHA256 digests. The runner checks identities
before launch. Use the committed `relay/scenarios/read.json`, not an edited copy.
Python 3 standard library only; no builds or public contacts.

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
