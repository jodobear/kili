# Capped history replay

Run `cargo test --locked --test serve_process changing_page_caps_exact_transcript_repeat`.
The retained `replay_capped_history` helper drives the real relay from
`capped-history.json`. No matcher or SDK history implementation chooses replies.

Fixtures copy unchanged from Applecider `tests/profile_trace/sdk/history.json`
at `f0e4ad5d59eb73f18efc53b3d61a586fb1cbc7bb`, indices 0, 3, 4, 5, 6.
Synthetic public test-key signatures, same author, kind 1; no private key retained.
Times are 104, 100, 100, 100, 99. Tied notes appear in ascending ID order.

Independent ordered expectations, zero-based fixture indices:

| Request | Inclusive since/until | Requested limit | Reply indices |
|---|---|---|---|
| first | 99/104 | 8 | 0, 2 |
| boundary | 99/100 | 8 | 2 |
| wider cap | 99/100 | 8 | 2, 1 |
| repeated boundary | 99/100 | 8 | 2, 1 |
| authorized repair | 100/100 | 8 | 2, 1, 3 |

Each reply ends with exactly one EOSE; caller sends CLOSE before next REQ.
Index 2 overlaps pages. Index 3 remains absent through repeated boundary despite
unchanged requested limit. Explicit caller-authorized exact-second query returns
all three tied IDs. This script models that authorization by an explicit request;
it does not implement permission policy or prove complete relay history. Index 4
is retained but never returned. EOSE alone proves neither coverage nor absence.

The process test compares literal IDs separately from action selection and checks
static count records, subscription retirement, listener/socket cleanup and repeat
observations. `immediate_read_interrupted_publication_repeat` combines immediate
read replies with publication receipt interrupted before acknowledgment, repeats
stop/EOF, and compares complete normalized logs. Existing reconnect/ID-reuse tests
remain responsible for stale callbacks across sessions.
