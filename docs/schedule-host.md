# Host authorization

Linux, Python 3.11+. The [example](../examples/schedule_host.py) runs one job with
an independently supplied policy. It holds no key and never derives permission
from job contents. Caller controls the host and filesystem.

```sh
python3 examples/schedule_host.py --cli /trusted/kili \
  --job /private/jobs/note --policy /private/authority/note.json
```

## Policy

Default-deny template; fill independently approved values before enabling:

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
Without it, sign-later denies. Caller owns signer lifecycle and identity; CLI
verifies signatures. Fixed fixtures test IPC, not real signing.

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
CLI per-destination checks still apply. See [execution and recovery](schedule.md).

## Outcomes and cleanup

| Host result | Action |
|---|---|
| `{"type":"host","error":"denied"}` | Preflight refusal |
| `{"type":"host","error":"inspection-required"}` | Dispatch may have occurred; inspect durable job |
| Missing output | Inspect; never infer safe retry |

Job reuse rules live in [schedule](schedule.md); restart or regrant does not reset them.

| Budget | Value |
|---|---|
| Operation / signer / peer | 75 s / 5 s / 3 s |
| Output / sign exchange | 4 MiB / 131072 UTF-8 bytes per request or response |
| Graceful drain / retirement drain | 2 s / separate 2 s |

On error/cancellation, close CLI stdin, drain, then ask its live supervisor to
retire its owned group. Never signal a parent-supplied PID or a reaped process.
Cancellation during OS creation waits to recover the handle; creation has no hard
bound. A late supervisor receives no grant after cancellation. Cleanup uncertainty
requires inspection. See [schedule](schedule.md) for storage and recovery rules.

For checks, see [host gate](testing.md#product-checks).

## Pipe protocol

For a custom host, invoke:

```text
kili schedule run --mode sign-later --job PATH --allow-id ID --allow-pubkey PUBKEY --correlation HEX64 --signer-stdio --signer-timeout-ms MS --timeout-ms MS URL [URL ...]
```

Host independently approves intent, key, window and ordered destinations. Supply
fresh 64-character lowercase-hex correlation and two exclusive, initially empty,
private per-child pipes. Files, sockets and terminals refuse before claim. Host
owns pipe freshness, peer identity and unrelated inherited descriptor closure;
CLI pipe checks cannot establish these. Nonblocking flags affect shared descriptors.

CLI durably consumes the job before emitting any request byte:

```json
{"type":"sign-request","version":1,"correlation":"HEX64","mode":"sign-later","id":"ID","pubkey":"PUBKEY","draft":{"pubkey":"PUBKEY","created_at":1700000000,"kind":1,"tags":[],"content":"text"},"due":0,"expires":18446744073709551615,"relays":["ws://127.0.0.1:17777/"]}
```

Host checks full request, current permission and signer availability. Return one
response, close stdin, then drain stdout through process exit:

```json
{"type":"sign-response","version":1,"correlation":"HEX64","status":"signed","event":{"id":"ID","pubkey":"PUBKEY","created_at":1700000000,"kind":1,"tags":[],"content":"text","sig":"SIG"}}
{"type":"sign-response","version":1,"correlation":"HEX64","status":"denied"}
{"type":"sign-response","version":1,"correlation":"HEX64","status":"unavailable"}
```

| Exchange rule | Requirement |
|---|---|
| Framing | Complete JSON + LF, optional JSON whitespace, then EOF |
| Strictness | Reject unknown/duplicate/escaped-duplicate members; invalid complete frames stop immediately |
| Size | Request/reply each 131072 encoded UTF-8 bytes, including LF/whitespace |
| Deadline | One monotonic budget covers request write, reply read, EOF and verification; expiry wins ties |
| Binding | Verify signature, expected ID/key and all five frozen draft values |
| Release | No dispatch before EOF, verified reply and durable signed save; recheck policy/window/stop after sync |

Partial request-output failure suppresses terminal stdout; inspect fresh show.
Correlation is not authentication. A valid signature proves neither current key
possession nor that external signing stopped. Host owns signer cancellation and
reaping.

| Signer reply / failure | Exit and error |
|---|---|
| Denied | 2, `permission-denied` |
| Unavailable or empty EOF | 1, `signer-unavailable` |
| Deadline | 1, `signer-timeout` |
| Invalid response | 2, `invalid-signer-response` |
