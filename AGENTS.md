# Working on Kili

Kili is a Rust port of nak. Read [product direction](docs/PRODUCT.md), the [nak map](docs/NAK.md) and [command design](docs/UX.md) before changing a command. Other command docs describe current behavior, not decisions to preserve. Correct behavior that conflicts with the direction and update its contract and tests in the same change. This does not relax the sending, authorization or approval rules below, or a scheduled job's fresh authorization for each run.

Use Applecider's [incremental delivery](https://github.com/jodobear/rustic-applesauce/blob/master/docs/PRODUCT.md#incremental-delivery), [review](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#review), [checks](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#checks) and [evidence](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#evidence-and-links) rules.

Recurring-failure prevention ownership follows [Applecider's working rules](https://github.com/jodobear/rustic-applesauce/blob/master/AGENTS.md#while-working).

## Cross-project coordination

Follow [shared cross-project coordination](https://github.com/jodobear/applecider/blob/master/CONTRIBUTING.md#cross-project-coordination). Within an authorized task,
needed issues, technical comments, cross-links and scoped PRs across Applecider,
Kili, Pipsqueak and Komori need no repeat permission. Use the existing project owner.
Keep any needed issue in the repository owning the fix. Add a linked issue only
for a distinct action. Report reproduction, revisions, blockers, fixing PR and verification.
Skip status mirrors. When merge is authorized, require independent review and green
required CI, then verify the merged tree. Third-party posting, tags/releases,
public-relay traffic and permission changes keep separate approval requirements.
Preserve public communication privacy and tool approval requirements.

## Executable checks

Use [executable behavior](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#executable-behavior) for acceptance and independent expectations. Local process checks and case coverage live in [docs/testing.md](docs/testing.md). Trusted binary handoff, pinned scenario, argv/output and cleanup requirements live in [CLI and scripted relay](docs/testing.md#cli-and-scripted-relay).

- Keep one writer per checkout and separate Cargo targets. Integrate only released commits; rerun affected cases after rebasing.

Before publication work, script rejection and lost acknowledgment separately. Never retry uncertain sends without caller policy. Scheduled-send checks must preserve exact signed event and destination policy across restart after acceptance but before acknowledgment storage.

## SDK replay

Use [downstream replay](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#downstream-replay) with [local replay commands and runner controls](docs/testing.md#sdk-replay). Keep private tests/results in this trusted checkout. Never run unreviewed contributions with private sources or credentials. Record intentional SDK differences in the [shared inventory](https://github.com/jodobear/rustic-applesauce/blob/master/docs/NOSTR-FIELD-GUIDE.md#applesauce-capabilities).
