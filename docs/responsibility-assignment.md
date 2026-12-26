# Evaluating possible owners

The assignment pass asks where one responsibility could live while the surrounding method stays in place. It keeps evidence, blockers and structural costs separate. A candidate owner can look reasonable by name yet require an unsupported change to control flow.

## Inspect one calculation

After the [walkthrough](walkthrough.md), inspect the sample dose choice.

```sh
"$BIN" --db "$DB" assignments "$M" |
  jq '.data.definitions[0].assignments |
      {candidates, choice:(.units[] | select(.kind=="value_choice"))}'
```

In the minimal project the current owner and a new calculation class are visible. The pump is a block parameter without a matching indexed definition. Adding a matching class to an experimental copy can expand the catalog. The spelling of a parameter is evidence for a hypothesis, never runtime type information.

## How owners enter the catalog

[Candidate discovery](../crates/analysis/src/design/responsibilities/assignment/candidates.rs) starts with the lexical owner. It can use a parameter's name and observed sends to suggest a receiver, an existing class associated with a consumer, or a new class for a supported extraction boundary. Each proposal identifies its evidence and blockers. A truncated lookup is a coverage limitation.

The [placement pass](../crates/analysis/src/design/responsibilities/assignment/mod.rs) compares each unit with the available owners. It checks control and data dependencies before measuring a move. Important blockers include the following.

* Reachability is unestablished, or the calculation lacks a single local output.
* A field access or implicit send depends on the original `self`.
* A captured write, additional state, setter or compound update exceeds the supported calculation boundary.
* A nonlocal exit or block protocol depends on its surrounding activation.
* An operand or execution context cannot be reconstructed at the new location.

The baseline keeps the original behavior. A reviewable placement still carries obligations for dispatch, effect order, stability and any associated invariant. The graph does not verify the proposed implementation.

## Read the cost vector

| Dimension | Interpretation |
|---|---|
| `decisions_left_in_caller` | Decisions retained in the original method |
| `explicit_arguments` | Inputs crossing the interface, excluding an implicit receiver |
| `external_input_sends` | Input observations that would still be external to the proposed owner |
| `new_types` | Additional types introduced by the move |
| `decisions_in_existing_types` | Decisions remaining in or added to existing types |
| `crossing_neighbors` | Distinct neighboring responsibilities separated by placement |

Keeping the dose choice leaves one local decision. A new calculation class removes it from the caller but introduces a type and requires stock and pump as arguments. A receiver method could make some input sends local, subject to receiver evidence and the semantics of moving those calls.

The frontier contains alternatives that no eligible competitor improves on every dimension with at least one strict improvement. Inspect `dominated_by`, `localized_sends`, `arguments` and `review` instead of collapsing these dimensions into a single readability score.

Individual placements assume surrounding units remain stationary. Their costs cannot simply be added when moving several units. Edges between moved units become internal. Use [architecture simulation](architecture-simulation.md) to recompute the cut and the state contract together.
