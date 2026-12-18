# Working on applecider-cli

Follow Applecider's [incremental delivery](https://github.com/jodobear/rustic-applesauce/blob/master/docs/PRODUCT.md#incremental-delivery) and [review rules](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#review). Ship one usable caller behavior per step. Name expected results and cleanup before editing. Preserve behavior during replacements. Review redesign and performance changes separately.

- Keep one writer per checkout and separate Cargo targets. Stagger heavy checks if measurements show contention. Integrate only released commits and rerun affected cases after rebasing.
- Apply the [semantic and lifecycle checks](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#behavior-across-implementations) to relevant changes. Record upstream omissions and intentional differences in the [shared inventory](https://github.com/jodobear/rustic-applesauce/blob/master/docs/NOSTR-FIELD-GUIDE.md#applesauce-capabilities).
- Save deterministic regressions and passing controls. When a failure class recurs, give one owner a preventive test or check. Add a scoped rule only when automation cannot observe it.
- Keep caller expectations independent. Show before and after evidence for removed coverage, changed snapshots, weaker assertions or benchmark baselines. Require independent review for those changes or any check exception.

## First caller checks

Start with one scripted command through public Applecider APIs. Check stdout records, stderr diagnostics and exit status from a separate process. Keep partial relay results visible. On EOF or cancellation, verify live subscriptions end and the process exits.

Before adding publication, script rejection and lost acknowledgment separately. Never retry an uncertain send without caller policy. For scheduled sends, test restart after acceptance but before saving the acknowledgment. Verify the exact signed event and destination policy survive.

## SDK changes

When the first executable suite lands, document its commands and join [downstream replay](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#downstream-replay). Run unchanged cases against the pinned and reviewed candidate SDK. If this repo has no SDK dependency, run the candidate client against the same scripts. Verify the revisions and nonzero test counts. Keep private results here.
