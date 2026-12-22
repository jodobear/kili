# Finite selections

`filter` prints one JSON filter without an envelope or network operation.
`fetch` uses the [finite JSONL schema](req.md#results). Each event row pairs
the signed `event` with its sorted `sources`. One `relay` row per URL follows
in argument order. A clean empty result has only relay rows and exits 0.

Keep verified event rows on partial results. Match each source URL to its
relay row and check `clean`. Even if all relays are clean, a shared
`retention_uncertain: true` means the store may have evicted events and
forces exit 1. Check the exit status and reject truncated streams or missing
relay rows before accepting the output.

`count` emits one count record instead of events, then preserves all relay
records. Author queries require `--author HEX --kind N --limit N`. Both
`fetch` and `count` require a timeout and explicit relays.

Optional `--since SEC` and `--until SEC` are inclusive unsigned 64-bit seconds.
Zero is valid; inverted intervals refuse. One optional `--tag NAME VALUE` accepts
one ASCII-letter name and one literal value up to 255 UTF-8 bytes, including empty
d. Commas stay literal. A second --tag refuses even with a different name.

Only `fetch` also accepts a root event ID instead of author and kind.

```sh
kili fetch --replies-to "$ROOT_HEX" --limit 20 --timeout-ms 10000 "$RELAY"
```

Use the full 64-digit lowercase hex event ID. For WSS use
`--public-read "$RELAY"` in place of the positional URL. This query requests
kind 1 notes from any author with an `e` tag naming the root. It rejects
author, kind, tag and time selectors. Kili verifies signatures and filter
matches. A mention can match, and a parent may be missing.

For ancestry checks, save the signed root separately. Extract each event
object from the event records into a JSONL file. Keep the original source
records for provenance. Run `kili thread inspect --root root.json --events
notes.jsonl --limit 20` offline to verify the supplied parent chains.

Count means distinct verified IDs selected after the shared limit in the retained
store. Accepted-frame evidence includes duplicates; count does not. An empty clean
selection gives zero. Missing/dirty peers keep valid partial output and exit 1.
Coverage stays unknown. This is not protocol COUNT or a historical total.

`profile --author HEX --timeout-ms MS URL...` sends kind 0/limit 1. It returns at most
one signed event from the SDK current slot, with sightings for that event only.
Malformed metadata content stays current; the command never substitutes older
readable content. Lower ID wins a timestamp tie. Clean miss emits no event, while
ordered relay evidence remains. Profile refuses other selectors.

Use 1 to 8 distinct numeric-loopback ws URLs or replace each URL with
`--public-read wss://host.name/`. See [public reads](req.md#public-reads).
Never mix the two. Limit 1..1000, timeout 1..60000 ms. No retries,
implicit destinations, hints or checkpoint grants. Input errors exit 2 before contact. Partial, interrupted or output failure
exits 1; clean result exits 0. The same verification, local filter admission, 8192
store capacity, conservative retention reports and owner retirement apply across
finite reads. Output is JSONL except raw offline filter JSON; diagnostics use stderr.
