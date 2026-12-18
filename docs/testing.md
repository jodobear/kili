# Checks

Rust 1.100.1. Initial dependency cache: `cargo fetch --locked`.
Offline checks:

```sh
cargo fmt --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline --all-targets
cargo build --locked --offline
```

CI runs locked native checks. Set `CARGO_BUILD_JOBS=2` to cap compiler jobs.
Keep each checkout's `CARGO_TARGET_DIR` separate.

`tests/process.rs` starts real CLI processes and independent owned loopback
WebSocket peers. No public relay, nested Cargo build or external evaluator.
10 Linux cases cover immediate signed events, empty EOSE, dedup and ordering,
post-filter limits, forged/unmatched/undecodable events, separate clean and
timed-out sources, CLOSED/disconnect, validation before contact, help,
broken stdout, redirects and SIGINT cleanup. SIGINT case requires Unix `kill`;
other platforms run nine. Peers observe socket teardown under deadlines.
Child processes use kill-on-drop on failed checks. Finite command ignores stdin.

SDK replay runs unchanged committed process cases twice:

```sh
dev/check-sdk ../rustic-applesauce abca682bb9deedab0e4b907c29dbcd75ecc7df1c
dev/check-sdk ../rustic-applesauce 59b78f4481d059bbb658b520f5ee93cf2a2bac59
```

Runner prints app and SDK SHAs, archives both commits into temporary dirs,
changes dependency to archived SDK only, checks Cargo metadata selected that
copy, then runs locked offline process suite. Zero passing tests fail runner.
Current app pin and either checkout stay untouched. Each replay owns its target.
Runner uses Rust 1.100.1, two jobs and `$HOME/.cache/tmp`; cached deps required.
Temporary replay copies removed after completion. Save command output externally
when evidence must survive. Commit tests before replay, since runner uses HEAD.

No proof, performance, live-network, Windows or IPv6 runtime claim from Linux
loopback results. Parent review and integration remain separate.
