# Offline preparation

`kili id npub HEX` encodes a public key. `kili id note HEX` encodes an event ID.
`kili id hex BECH32` decodes an npub or note. Each emits one JSONL identifier
record. Its exact schema is `{"type":"identifier","format":"hex","value":"..."}`
for decoding. Encoding uses `"format":"npub"` or `"format":"note"`, with the
encoded string in `value`. Read `value`, never guess among object fields.
Decoding requires canonical lowercase npub/note text, including padding and
Bech32 checksum. Hex encoding inputs retain existing hex-case acceptance.
These three commands accept at most 128 bytes. The hex decoder accepts only
npub and note. See [public pointers](#public-pointers) for other public forms.
No identifier command accepts a secret key or contacts a relay.

Prepare an unsigned note with explicit public identity, time and kind:

```sh
printf hello | kili draft --pubkey 79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798 --created-at 60 --kind 1
```

Content is UTF-8, at most 65536 bytes. Output contains pubkey, created_at, kind,
empty tags and exact content. It contains no ID or signature. Timestamp 0 and
kind 0 are allowed. All options are required once. No clock or identity is inferred.
Exit 0 means output written, 2 means invalid input, 1 means output failure.
A draft grants no permission to sign, schedule or publish.

For authorized external signing, a trusted caller may supply
`examples/external_signer.py`'s `ExternalSigner` as the callback to
`examples/schedule_host.py`'s `execute`. Provide an absolute executable argv and
explicit environment from outside job data. The executable must accept draft
JSON on stdin and emit exactly one signed event on stdout. The adapter does not
discover keys or start itself from a stored job. It bounds each output stream,
checks exact draft and ID, and reaps its supervisor on cancellation/timeout.
The supervisor remains the live owner of its session until a private Unix
control socket closes. Only that supervisor signals its own group. The caller
never signals a numeric PID after reap. Cleanup drains both pipes with a
two-second budget; missing cleanup evidence requires inspection, never retry.
Kili owns cryptographic verification. The host reloads policy before signing
and before releasing a response. See [host contract](schedule-host.md).
No retry follows an uncertain send or a consumed job.

## Replies and thread inspection

For a direct reply, give the same signed top-level note as `--root` and
`--parent`. For a nested reply, keep the original root and give the selected
reply as the parent. Each file must contain one signed event within 65536
bytes. The reply uses both root and reply markers. It includes one notification
per distinct root author, parent author and explicit `--mention` key.

```sh
printf 'Thanks' | kili draft reply --pubkey "$AUTHOR" --created-at 120 --root root.json --parent parent.json
kili thread inspect --root root.json --events notes.jsonl --limit 20
```

Use a lowercase public key for `AUTHOR`. A signed parent can claim a root
without providing the chain. Inspection follows the supplied parents back
to the root. It verifies every row, including duplicates, before writing
output. The event file accepts up to 1000 rows and 1 MiB. The output limit
includes the root. Remaining events sort by increasing timestamp, then ID.
Check `unresolved` for the IDs of replies with missing ancestors, `invalid` for inconsistent ancestry,
`excluded` for unrelated rows and `omitted` for matches beyond the limit.
Coverage stays unknown.

Add `--missing-parents` to include a sorted `missing_parents` array. If a
child needs an absent parent and a grandchild replies to that child, both
replies are unresolved. The missing parent ID appears once. Supply the
parent in the event file and inspect again. Another gap may surface.
An empty array only describes the supplied paths. Kili never fetches
events or follows relay hints during inspection.

## Reactions and reposts

`draft reaction` takes its reaction text from stdin. `draft repost` takes
the signed event from `--event` and a relay hint from `--relay`. It ignores
stdin. Use `--generic` only for non-note targets. Protected reposts omit the
embedded event. The hint cannot authorize a connection.

These commands prepare unsigned drafts offline. Replies and reactions accept
up to 65536 bytes of UTF-8. All three typed drafts check that the signed EVENT
frame would fit 65536 bytes. The scheduler checks the bytes it actually reads
separately. Escaped control characters can put its input over the limit.

## Public pointers

`id nevent ID [--author HEX] [--kind N] [--relay URL ...]` encodes an event
pointer. Supply the author and kind separately when known.
`id nprofile PUBKEY [--relay URL ...]` encodes a profile pointer.
`id naddr IDENTIFIER --author HEX --kind N [--relay URL ...]` encodes an address.
The identifier may be empty. Use lowercase hex for public keys and decimal
integers from 0 through 65535 for kinds.

`id inspect CODE` accepts canonical lowercase nevent, nprofile and naddr.
Encoders return the encoded string in the JSONL record’s `value` field.
Inspection returns an object in `value` with an ordered `relays` array.

| Pointer | Other fields |
| --- | --- |
| nevent | `id`, optional `author` and `kind` |
| nprofile | `pubkey` |
| naddr | `identifier`, `pubkey`, `kind` |

Inspection accepts valid fields in any order. It rejects unknown fields,
duplicate identity fields, malformed lengths, invalid UTF-8, invalid keys,
noncanonical padding and bad checksums.

Pointers have a 1023-byte encoded limit and at most 8 relay hints. Each TLV
value can occupy at most 255 bytes, including the UTF-8 address identifier.
Relay validation rejects raw whitespace, controls, fragments and nonempty
credentials. Valid hints keep their original spelling, including an empty
userinfo marker such as `wss://@relay.example/`. A hint grants no permission
to contact a relay. Invalid input exits 2 with empty stdout. Output failure
exits 1. Diagnostics go to stderr.

## Offline lookup preview

`kili id preview POINTER` accepts canonical lowercase `nevent` or `naddr`.
It emits one JSONL row with `type: "lookup-preview"`, an exact `filter` object and
ordered `relay_hints`. Repeated hints remain repeated. `nprofile` stays an
inspection/encoding input, not a preview target.

The SDK constructs the filter after Kili validates known fields, public keys,
kinds 0..65535, URLs and existing limits: 1023 encoded bytes, 255 bytes per TLV
field and eight hints. An empty address identifier emits `"#d":[""]` explicitly.
Optional event author/kind constraints remain present. No fields are inferred.
This is filter preparation, not event-match validation or a completeness claim.

Preview ignores stdin, opens no relay and grants no permission from hints. It
does not sign, fetch or write files. Invalid input exits 2 with empty stdout;
output failure exits 1. Existing `id inspect` and encoders are unchanged.
