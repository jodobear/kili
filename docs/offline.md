# Offline preparation

`kili id npub HEX` encodes a public key. `kili id note HEX` encodes an event ID.
`kili id hex BECH32` decodes an npub or note. Each emits one JSONL identifier
record. Its exact schema is `{"type":"identifier","format":"hex","value":"..."}`
for decoding. Encoding uses `"format":"npub"` or `"format":"note"`, with the
encoded string in `value`. Read `value`, never guess among object fields.
Decoding requires canonical lowercase npub/note text, including padding and
Bech32 checksum. Hex encoding inputs retain existing hex-case acceptance.
Inputs are at most 128 bytes. Secret identifiers and other NIP-19 forms
are refused. These commands perform no network operations.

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

## Public pointers

`id nevent ID [--author HEX] [--kind N] [--relay URL ...]` encodes an event
pointer. Author and kind are optional, explicit inputs; neither is inferred from
an event ID. `id nprofile PUBKEY [--relay URL ...]` encodes a profile pointer.
`id naddr IDENTIFIER --author HEX --kind N [--relay URL ...]` encodes an address.
The identifier may be empty. Keys must be valid lowercase public keys; kinds
are decimal 0..=65535.

`id inspect CODE` accepts canonical lowercase nevent, nprofile and naddr.
The identifier JSONL envelope stays the same. Encoders return a string `value`;
inspection returns an object `value` with ordered `relays`, plus `id` and optional
`author`/`kind`, `pubkey`, or `identifier`/`pubkey`/`kind`, respectively.
Inspection preserves valid TLV order differences without requiring encoder order.
Unknown fields, duplicate identity fields, malformed lengths, invalid UTF-8,
keys, padding or checksums are refused. Secret forms are never accepted.

Pointers have a 1023-byte encoded limit and at most 8 relay hints. Each TLV field,
including the address identifier, has a 255-byte UTF-8 wire limit. Hints must pass strict relay-identity validation, including rejection of raw
whitespace, controls, fragments and userinfo. Valid original hint spelling stays
unchanged. Hints remain untrusted data; these commands never open a connection
or grant permission to contact a relay. Existing npub/note/hex behavior and its
128-byte limit remain. Invalid input exits 2 with empty stdout; output failure
exits 1. Diagnostics go to stderr.
