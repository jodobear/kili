# Working on applecider-cli

Use Applecider's [incremental delivery](https://github.com/jodobear/rustic-applesauce/blob/master/docs/PRODUCT.md#incremental-delivery), [review](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#review), [checks](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#checks) and [evidence](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#evidence-and-links) rules.

Recurring-failure prevention ownership follows [Applecider's working rules](https://github.com/jodobear/rustic-applesauce/blob/master/AGENTS.md#while-working).

## Executable checks

Use [executable behavior](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#executable-behavior) for acceptance and independent expectations. Local process checks and case coverage live in [docs/testing.md](docs/testing.md). Trusted binary handoff, pinned scenario, argv/output and cleanup requirements live in [CLI and development relay](docs/testing.md#cli-and-development-relay).

- Keep one writer per checkout and separate Cargo targets. Integrate only released commits; rerun affected cases after rebasing.

Before publication work, script rejection and lost acknowledgment separately. Never retry uncertain sends without caller policy. Scheduled-send checks must preserve exact signed event and destination policy across restart after acceptance but before acknowledgment storage.

## SDK replay

Use [downstream replay](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#downstream-replay) with [local replay commands and runner controls](docs/testing.md#sdk-replay). Keep private tests/results in this trusted checkout. Never run unreviewed contributions with private sources or credentials. Record intentional SDK differences in the [shared inventory](https://github.com/jodobear/rustic-applesauce/blob/master/docs/NOSTR-FIELD-GUIDE.md#applesauce-capabilities).
