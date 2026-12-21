# Independent foreground host authorization

The Linux Python 3.11+ [host example](../examples/schedule_host.py) runs one
foreground job through a caller-selected trusted CLI binary. It never creates
permission from job contents, launches a signer, handles keys or retries a send.
The caller controls the policy file and all its ancestor directories separately
from the job and its inputs. Do not store policy beneath the job. Missing,
malformed, duplicate-field, nonprivate or expired policy denies execution.
This is a local trusted-host example, not a multi-user authorization service.

Policy is one private caller-owned JSON file with exactly these fields:

```json
{"version":1,"allow":false,"mode":"signed","id":"EXPECTED_EVENT_ID","pubkey":"EXPECTED_PUBLIC_KEY","draft":{"pubkey":"EXPECTED_PUBLIC_KEY","created_at":1700000000,"kind":1,"tags":[],"content":"caller-approved text"},"due":0,"expires":18446744073709551615,"relays":["ws://127.0.0.1:17777/"],"not_before":0,"not_after":0}
```

This default-deny template is not executable permission. The caller must supply
independently approved exact ID, public key, original five-field draft, ordered
canonical destinations and job window. IDs and keys are lowercase 64-digit hex.
Set `allow` to true and choose a current `[not_before, not_after)` permission
window only after authorization. Copying these values from `schedule show` does
not establish independent permission. `not_after` is separate from job expiry.
Replace policy atomically when permissions change. File group/other access is
refused. Hostile same-UID writers, ancestor replacement and malicious storage
remain outside the trust model.

For a pre-signed job:

```sh
python3 examples/schedule_host.py --cli /trusted/kili \
  --job /private/jobs/note --policy /private/authority/note.json
```

For sign-later, a trusted Python host imports the module and calls
`await execute(cli, job, policy_path, signer=callback)`. The async callback receives
one independently checked sign-request and returns a signed event from the
caller's signer integration. The example opens no signer and stores no key.
Without a callback, sign-later denies. The caller owns callback cancellation,
external signer deadlines, identity and cleanup; signature verification remains
in the CLI. An event fixture callback is suitable for local tests only.

Preflight refusal reports `{"type":"host","error":"denied"}`. Once dispatch
may have occurred, timeout, I/O or invalid terminal evidence reports
`{"type":"host","error":"inspection-required"}`. This is uncertainty, never
permission to resend. Inspect durable job evidence; missing host output also
requires inspection.

Each invocation reloads authority, checks `show` against it, and refuses jobs
that are no longer scheduled. Grants come from policy, not the inspected job.
Authority is reloaded immediately before dispatch. Sign-later additionally
reloads before calling the signer callback and before releasing its response.
Any policy difference or expiry denies. Revocation after dispatch cannot unsend
bytes or continuously revoke an active destination pass. The CLI's existing
per-destination window, grant, storage and stop checks still apply unchanged.
The host adds no ongoing per-destination policy service.

The host budgets 75 seconds for an operation, a 5-second signer exchange and a
3-second operation budget per peer. Output is bounded by the existing 4 MiB
schedule limit, sign-request/reply by 131072 bytes. On host error or cancellation,
the example first closes CLI stdin. It allows two seconds of graceful drain,
then asks the live supervisor to retire its own group and waits for retirement.
An interrupted operation reports inspection-required. No parent PID signal is
sent, and an eight-peer sequence is not assumed to finish within this grace.
Cancellation during OS creation waits to recover its handle; creation itself
has no hard bound. A late supervisor receives no launch grant after cancellation. Inspect durable job evidence
after interruption. A restart or regrant never resets a consumed/attempted job.
No outcome permits retry or resuming an unstarted suffix. See the complete
[G1-G4 contract](schedule.md) for private storage, loopback and uncertainty limits.

[Process acceptance](../dev/test-schedule-host.py) uses real fresh host and CLI
processes, independent policy files, a fixed public signed fixture and owned
loopback WebSocket peers. No keys, real signer or public relay is used.

```sh
CLI_UNDER_TEST=/trusted/kili python3 -B dev/test-schedule-host.py
```

Acceptance checks allowed ordered delivery, restart denial, malformed/default-deny
policy, identity/draft/order mismatches, expiry and reload revocation before
callback/response, crash after an observed request and no resend after uncertain
signed delivery. Observed callback and relay contact counts distinguish denial
from a silent process failure. No power-loss or public-network claim.

The acceptance runner requires ordinary Python assertion semantics and refuses
startup under `python3 -O`, before opening peers or workers. Worker cleanup waits for its owned direct process and does not signal a
reaped PID or its former group. The trusted Kili host closes signer stdin and
drains output with two seconds of grace, then retires the owned group and drains
with a separate two-second retirement budget, without parent PID signals.
Cleanup or creation uncertainty requires inspection, never retry. Peer errors remain
visible during teardown. Positive checks require exact contact/delivery counts
and destination order. Injected post-dispatch I/O, timeout and terminal failures
must report inspection-required and cannot cause a restart to resend.

The host reloads authority synchronously at run-CLI supervisor launch authorization,
after process creation completes and before releasing its `G` launch byte.
This recheck applies to the run CLI, not external signer creation. The host checks
before callback entry and response release. Revocation during external signer
creation may still permit signing. A persistent policy change prevents response
release and delivery, but the sign-later job is already consumed. Inspect it;
neither restart nor regrant permits a fresh attempt.
Revocation or expiry during delayed creation leaves a pre-signed job scheduled
and prevents relay contact. This is a launch cutoff, not continuous revocation.

Signer requests and host responses use compact UTF-8 JSON. The 131072-byte
limit counts encoded bytes, without expanding Unicode into ASCII escapes.
The adapter rejects an oversized request before starting any external process.
The independently supplied policy file remains limited to 65536 bytes. Raw draft
content and the final encoded EVENT have separate limits; escaping, tags and
other signed fields count toward the encoded EVENT ceiling.
