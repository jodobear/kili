# Host authorization

Linux, Python 3.11+. The [example](../examples/schedule_host.py) runs one job with
an independently supplied policy. It holds no key and never infers permission
from job contents. This is a trusted local integration, not a multi-user service.

```sh
python3 examples/schedule_host.py --cli /trusted/kili \
  --job /private/jobs/note --policy /private/authority/note.json
```

## Policy

```json
{"version":1,"allow":false,"mode":"signed","id":"EXPECTED_EVENT_ID","pubkey":"EXPECTED_PUBLIC_KEY","draft":{"pubkey":"EXPECTED_PUBLIC_KEY","created_at":1700000000,"kind":1,"tags":[],"content":"caller-approved text"},"due":0,"expires":18446744073709551615,"relays":["ws://127.0.0.1:17777/"],"not_before":0,"not_after":0}
```


| Requirement | Rule |
|---|---|
| Authority | Caller independently approves exact ID, key, five-field draft, job window and ordered destinations |
| Permission | `allow:true` and current `[not_before,not_after)`; separate from job expiry |
| File | Caller-owned, private, at most 65536 bytes; all ancestor directories trusted |
| Placement | Separate from job and user-controlled inputs; never beneath job |
| Updates | Atomic replacement; malformed, duplicate-field, missing, nonprivate or expired policy denies |
| Identity | IDs/keys are 64 lowercase hex digits |

Copying `schedule show` values is not independent approval. Hostile same-UID
writers, ancestor replacement and malicious storage are outside this trust model.

## Sign-later callback

Import the module and call `await execute(cli, job, policy_path, signer=callback)`.
The async callback receives a checked sign-request and returns a signed event.
Without it, sign-later denies. Caller owns signer integration, cancellation,
deadlines, identity and cleanup; CLI verifies signatures. Fixture callbacks prove
IPC/verification only, not real signing.

| Authority checkpoint | Effect |
|---|---|
| Start | Reload policy, compare job, require scheduled state |
| Run-CLI launch | Recheck after supervisor creation, immediately before releasing launch authorization |
| Callback entry | Recheck before asking signer |
| Response release | Recheck after signing, before passing reply to CLI |

The launch check applies to CLI, not external signer creation. Revocation during
signer creation may still permit signing; persistent change prevents reply release
and delivery. Sign-later is already consumed. Delayed CLI launch refusal leaves a
pre-signed job scheduled. Neither mechanism continuously revokes bytes already sent.
CLI per-destination checks still apply.

## Outcomes and cleanup

| Host result | Action |
|---|---|
| `{"type":"host","error":"denied"}` | Preflight refusal |
| `{"type":"host","error":"inspection-required"}` | Dispatch may have occurred; inspect durable job |
| Missing output | Inspect; never infer safe retry |

Restart or regrant never resets a consumed/attempted job or resumes a suffix.

| Budget | Value |
|---|---|
| Operation / signer / peer | 75 s / 5 s / 3 s |
| Output / sign exchange | 4 MiB / 131072 UTF-8 bytes per request or response |
| Graceful drain / retirement drain | 2 s / separate 2 s |

On error/cancellation, close CLI stdin, drain, then ask its live supervisor to
retire its owned group. No parent PID signals or signals to reaped processes.
Cancellation during OS creation waits to recover the handle; creation has no hard
bound. A late supervisor receives no grant after cancellation. Cleanup uncertainty
requires inspection. See [schedule](schedule.md) for storage and recovery rules.

Run the integration check after building the trusted CLI:

```sh
CLI_UNDER_TEST=/trusted/kili python3 -B dev/test-schedule-host.py
```

The runner uses fixed public fixtures and owned loopback peers; no real signer or
public-network claim. It refuses optimized Python because assertions are required.
