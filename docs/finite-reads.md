# Finite selections

`filter` prints one JSON filter without an envelope or network operation.
`fetch` returns the existing finite event and ordered relay JSONL records.
`count` uses the same fetch and filter, emits one count record instead of events,
then preserves all relay records. These commands require `--author HEX --kind N
--limit N`; fetch/count also require `--timeout-ms MS URL...`. Use command help
for runnable examples. Existing req behavior remains.

Optional `--since SEC` and `--until SEC` are inclusive unsigned 64-bit seconds.
Zero is valid; inverted intervals refuse. One optional `--tag NAME VALUE` accepts
one ASCII-letter name and one literal value up to 255 UTF-8 bytes, including empty
d. Commas stay literal. A second --tag refuses even with a different name.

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
