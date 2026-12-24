# Checks

Rust 1.100.1. Initial dependency cache: `cargo fetch --locked`.
Offline checks:

```sh
cargo fmt --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline --all-targets
cargo build --locked --offline
```

Run focused checks locally and record revisions and results in the PR
for independent review. [CI](../.github/workflows/ci.yml) selects Guidance only
for regular prose edits to root AGENTS.md under trusted base rules. Guidance
checks references without executing contributor commands. Mixed edits, examples,
unknown input and missing planner output require the full
[checks](../.github/workflows/checks.yml). Native, fresh G4 and gate controls remain
separate. Require the complete CI result on the PR head before merging.
Master reuses only the latest complete passing PR attempt with the same tested
merge tree, base, head and job inventory. Dependency, workflow and CI-tooling
changes always run in full on PR and master, as do release candidates.

The CI helpers in dev/shared are generated from an immutable Applecider tooling
revision, independent of the SDK pin. Offline drift and adapter controls:

```sh
python3 -IB dev/shared/pin.py
python3 -B dev/test-passed-pr.py
python3 -OB dev/test-passed-pr.py
```

Use a reviewed Applecider checkout's dev/export-shared with the full tooling
revision and this checkout's root to update or roll back. Repeat with --check
for independent source comparison. Commit generated files together. Preserve
local edits before recovering from a refused update. CI uses committed copies
without fetching tooling or requiring a sibling checkout.

Set `CARGO_BUILD_JOBS=2` to cap compiler jobs.
Keep each checkout's `CARGO_TARGET_DIR` separate.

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

Use the Cargo-selected binary for native process tests. The host gate requires a
prior build and also runs signer lifecycle and Unicode signing controls. It
refuses optimized Python because its assertions are required.

These tests use owned loopback peers, disposable state and fixed public signed
fixtures. No production keys, public relays or external signing service required.
Linux-only cases use signals, private Unix paths and failing pipes. Check platform
cfgs before interpreting an absent case as coverage.

## Test maintenance

- Define expected wire messages, exits and persisted state independently of the
  implementation. Never refresh frozen expectations merely to make tests pass.
- Preserve authorization checks at each destination, exact signed event and
  ordered grants across restart. A consumed job or uncertain send cannot be retried
  by restarting, regranting permission or changing the clock.
- Separate rejection, lost ACK, storage failure and cleanup failure. Keep valid
  partial read results; EOSE never proves complete history. Check current filters
  after checkpoint restore; cached sightings never grant fresh network demand.
- Preserve existing deadlines. Forced cleanup must not turn a timeout into success.
  Observe protocol progress with receipts or barriers, not sleeps. Reap owned
  children, join workers and drain output before asserting listener refusal.
  Resource errors or a timeout leave closure unknown. Never signal a reaped PID.
- Keep descriptor leases around process startup and listener retirement. In
  fixed-time signer tests, acquire the exclusive lease before creating pipes;
  close the reply writer before releasing it. Do not launch children or wait for
  another lease while holding it. Inherited writers can prevent EOF.
- Drive deadline boundaries through the real parser and pipe adapter. Kernel EOF
  does not prove Tokio cached readiness. Resume real time before bounded drains.
  Preserve original request/read/EOF deadline and reject a reply tied with expiry.
- Exercise crash recovery in fresh processes. Filesystem fault injection does not
  establish power-loss safety; task cancellation does not prove a natural transport
  shutdown failure. Keep those claims separate.
- Keep ignored crash helpers under their owning tests. A filtered command can exit
  successfully with zero tests; require named successes and a nonzero pass count.
- Keep mutations in disposable copies with separate targets. Confirm the intended
  assertion rejects the mutation, not an unrelated setup failure. Independent
  review and actual SDK replay remain required.

## Frozen G4

`dev/check-g4-suite` builds a fresh default CLI, selects its Cargo JSON artifact,
copies it into a private directory and verifies its hash before and after tests.
It requires exactly 47 listed and passing cases, with none failed, ignored,
measured or filtered. Caller build artifacts remain untouched.

`dev/check-g4` runs the full native suite serially before the same G4 gate. CI
runs native separately, so it uses `dev/check-g4-suite`. Do not substitute
prebuilt binaries, relax the frozen oracle or add production fault flags.

Temporary state belongs under `$HOME/.cache/tmp`; create that directory first.
Use a fresh private job root. The runner supplies `CLI_UNDER_TEST` and
`SCHEDULE_TEST_ROOT`, retires owned children and rejects changed binaries or
leftover jobs. Pipe drains have two-second bounds; guarded fresh child checks
have three-second bounds. These do not preempt synchronous filesystem calls.
Abnormal process-group cleanup requires separate external supervision.

Historical listener-refusal and timing failures remain unattributed. Preserve
failed attempts separately from later passes. Loopback results do not establish
public-network, Windows, IPv6, power-loss or performance guarantees.

## SDK replay

Each Rust suite emits `SDK_SUITE NAME` before its test output. Keep names unique and stable across SDK revisions. Preserve the full log, including ignored tests. Applecider's paired replay compares test names and outcomes within each suite. Record retries and any manual correction separately from the final passing attempt. For measured tasks, use the [shared closeout procedure](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#tool-checks-and-task-measurements) with project `kili`. Keep records private.

Commit CLI changes first. The [runner](../dev/check-sdk) archives CLI HEAD and a
local SDK commit. Set `SDK_CANDIDATE` to the reviewed SDK's full SHA. Run the
pin first, then the candidate.

```sh
dev/check-sdk ../rustic-applesauce 22872545f7f987000586c97e7a74effe40296c75
dev/check-sdk ../rustic-applesauce "$SDK_CANDIDATE"
```

The runner also accepts the exact pinned dependency shape with
`features = ["nip19"]` and preserves it during archive path substitution. The
default shape stays featureless and emits no feature receipt. Tooling support
alone does not enable the feature in the application.

For the enabled shape, locked offline Cargo metadata must identify the actual
Kili and SDK archives, a direct normal SDK edge, SDK features exactly `["nip19"]`,
and the same unique normal bech32 dependency for both packages. After validation,
`SDK_NIP19` carries Cargo's complete unchanged `resolve` object, including every
node, feature, dependency kind and target. SDK pairing owns full comparison of
both graphs and the committed lock. A receipt alone never passes replay: all
normal suites, identities and G4 remain required. Run controls in ordinary and
optimized Python modes.

Use reviewed code only. Replay can access private sources. Save the command,
printed revisions, environment and suite output privately before discarding logs.
Mock controls and prebuilt relay checks cannot establish SDK compatibility.

Replay changes only the archived dependency and lock entry. Locked offline
`cargo pkgid` requires one SDK at the archived path. `cargo tree` checks the CLI
root and direct normal SDK dependency, including version and path. Cache crates
for Cargo's selected target (`build.target` or `CARGO_BUILD_TARGET`). Unused
targets need no downloads.

Each run uses Rust 1.100.1, two jobs and a separate target under
`$HOME/.cache/tmp`. Temporary copies disappear on exit. Each suite needs a
nonzero passing count. The runner selects suites, including relay library, serve process and binary tests,
serial deferred-process tests and protected default-image G4 acceptance.
Use command output for current counts.

Run [mock controls](../dev/test-check-sdk.py) separately. No SDK checkout,
build or network required.

```sh
python3 -B dev/test-check-sdk.py
python3 -O -B dev/test-check-sdk.py
```

[CI](../.github/workflows/checks.yml) runs both variants separately from native
checks and G4. Fake Cargo and Git reject unexpected commands. Controls cover
archive selection, command failures, artifact identity and layout, private temp
roots, caller sentinel preservation and exact G4 results. Empty, failed and
ignored-only suites must fail. Ignored helpers may accompany passing tests.

Linux loopback results establish no proof, performance, public-network, Windows
or IPv6 claim. Independent review and integration remain separate.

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

`dev/check-relay` checks trusted prebuilt CLI/relay handoff on owned IPv4 loopback
peers. Uses Python 3 stdlib and explicit CLI/relay binaries. No builds,
public relays or added packages. Supply trusted binaries and SHA256 digests.
The `ordered_reads` scenario must match `relay/scenarios/read.json`
with SHA256 `0fd30e130d2042691961a9f240eec6feab5ab70922eea06b91a2b26921925851`.
Runner checks all hashes before starting either binary. Run the controls separately.

```sh
export TMPDIR="$HOME/.cache/tmp" TMP="$HOME/.cache/tmp" TEMP="$HOME/.cache/tmp"
python3 -B dev/test-check-relay.py
python3 -B dev/test-check-publish.py
```

Use a new output directory for each run. Output must live below
`$HOME/.cache/tmp`. Runner preserves process transcripts, argv, exit/cleanup
status and `summary.json`. Stdout prints deterministic case summaries without
ports, PIDs or timings. Add `--case interrupted` for focused disconnect replay;
`--case empty` checks its nearest clean control. Full run includes exact ready
URL handoff unchanged, repeated signed duplicates reduced to one event,
cross-source duplicates, clean plus silent source with partial results,
disconnect retaining its event and empty EOSE. Signed event fields and source
lists must match exactly. Disconnect requires `failure`, never `closed`.
The scripted relay cannot send CLOSED; native process tests cover actual CLOSED.

Ready deadline is 4 seconds, CLI exit deadline 8 seconds, relay stop deadline
3 seconds. Each stdout/stderr stream has a 1 MiB cap. Failed deadlines/output
limits fail the case; cleanup still terminates and reaps children. Successful
cleanup requires relay exit 0 and listener refusal after stop. Oracle controls
reject wrong terminals, missing/changed events, missing reports, false clean
results, wrong exits and unsafe URLs. Synthetic controls also check unchanged
ready URL argv, output overflow and forced cleanup. These checks establish Linux
loopback handoff only. They do not establish public-relay or cross-platform behavior.
