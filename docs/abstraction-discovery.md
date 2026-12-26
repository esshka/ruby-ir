# Discovering candidate abstractions

A method may contain several plausible boundaries at once. A shared calculation can live inside a stateful object, and the stateful object can participate in a larger process. Discovery preserves these nested alternatives so the reviewer can decide how much behavior belongs together.

## Inspect the candidate groups

Use the [sample project](walkthrough.md).

```sh
"$BIN" --db "$DB" abstractions "$M" |
  jq '.data.definitions[0].abstractions |
      {status, groups:[.candidates[] | {id, kind, members, contains, reasons, state_boundary}]}'
```

| Group | Members in the sample | Question |
|---|---|---|
| Calculation | 5 | Can a helper choose one dose for both consumers? |
| State | 0, 4, 5, 7 | Can a single owner initialize stock, test it, calculate and update it? |
| Process | 0, 2, 3, 4, 5, 7 | Can the same owner drive the iteration and skip policy? |

The external log remains outside all three groups. It receives the same dose, but sharing a value does not transfer responsibility for recording it. The collection source can remain outside even when iteration moves. Look at the group's inputs, operands and external effects.

## Construction

[The grouping pass](../crates/analysis/src/design/responsibilities/abstractions/groups.rs) indexes the original graph once, including writers, readers, predecessors and consumers.

1. Start a calculation at a shared result boundary with no state write in the producer. Absorb private data preparation when its uses permit the move. Stop at a shared producer whose other consumers still need it.
2. Form hypotheses for individual state slots and connected sets. A common loop alone is insufficient to merge independent state variables. A coupled update can add a multi-slot hypothesis while preserving smaller alternatives.
3. Build each state group from initialization, reads, writes and related calculation evidence. Require a captured update. Expand the data dependencies and retain the reason each unit joined.
4. Expand toward a process using activation and control evidence. A skip condition can support a bound without belonging to the smaller state group. Keep distinct alternatives when expansion contributes meaningful members.

[Candidate reporting](../crates/analysis/src/design/responsibilities/abstractions/mod.rs) records links, containment, interfaces, contracts and review items. Members are unit IDs in the original graph. Follow `reasons` to distinguish direct state access, a shared result, a bound witness or an activation dependency.

## Test the boundary

Check `state_boundary` before suggesting encapsulation. An outer read after iteration can require an exported final value. An in-loop external reader may require a query per activation. An external writer or a second state lifetime calls for further investigation. A closed boundary means the modeled accesses are accounted for. It says nothing about reflective access in unmodeled code.

Each invariant refers to a state contract. Preserve its conditional requirements and note which witnesses remain outside the group. Inspect `simulation` if the shape admits a placement scenario. Groups can be useful even when no scenario supports generating code.

## Cost and limits

The search enumerates shared calculations and state sets instead of every subset of units. For H boundaries and S state sets, the candidate upper bound is H + 2S. Current limits include 64 state slots, 128 boundaries, at most 128 potential groups and a work guard on the product of this bound and graph size. A `group_budget` response indicates incomplete analysis. See [cross-method comparison](abstraction-similarity.md) for checking reuse across other definitions.
