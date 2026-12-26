# Cross-method abstraction similarity

Use structural similarity to find other methods that may deserve inspection. The search compares the groups discovered in one definition with groups in other definitions in the same snapshot. It reports why they matched and how much of the project it could inspect.

## Find a neighboring process

Use the two spectrometer queries in the [walkthrough](walkthrough.md).

```sh
"$BIN" --db "$DB" similar-abstractions "$L" --limit 5 |
  jq '.data | {status, coverage, groups:[.results[] |
      {source,same_profile_definitions,neighbors:[.neighbors[] |
       {definition,relation,basis_points}]}]}'
```

Choose a candidate from `abstractions` and pass `--candidate ID` to narrow the query. `--limit` bounds the number of other definitions shown per source group, from 1 to 20 with a default of 5. It does not limit the population scanned. A missing or ambiguous source, unsupported method or nonexistent candidate has a distinct diagnostic.

## Normalize evidence

[Profiles](../crates/analysis/src/design/responsibilities/abstractions/similarity/profile.rs) describe operations, binding roles and wiring within and across group boundaries. Names and local expression IDs would make independently written code hard to compare. A profile retains structural roles while the report retains evidence pointing back to the original source.

Only groups of the same form are compared. Six channels provide independent information.

| Channel | What to inspect |
|---|---|
| `structure` | Kinds and counts of participating units |
| `expressions` | Normalized operations |
| `flow` | Connections and value movement |
| `context` | Relationships to surrounding units |
| `contracts` | State updates, shared steps and conditional laws |
| `effects` | Observations and effect evidence |

## Compute a deterministic score

[Scoring](../crates/analysis/src/design/responsibilities/abstractions/similarity/mod.rs) treats each channel as a multiset. For a token t, take the smaller count on the two sides for intersection and the larger count for union.

```text
I = sum(min(left[t], right[t]))
U = sum(max(left[t], right[t]))
channel = floor(10000 * I / U)     when U > 0
score = floor(sum(channel) / number_of_nonempty_channels)
```

Two absent features earn no points. If one side contains two copies of an operation and the other contains one, only one contributes to the intersection. A channel with that single token scores 5,000 basis points.

`same_profile` additionally checks equality of the feature bags, wiring and ordered unit kinds and operations. A score alone cannot establish this relation. Explanatory alignment pairs equal normalized operations first, then unused units of the same kind in lexical order. Alignment does not alter the score.

## Read coverage before interpreting absence

[The engine](../crates/engine/src/similarity.rs) streams other definitions and keeps the best compatible group per definition for each source group. It orders by score and exact profile evidence, with stable symbol, definition key and group ID tie breakers. Coverage distinguishes definitions without relevant writes, unsupported analyses, empty groups and actual comparisons. The reported matches for individual pieces of contract evidence are counted independently of the displayed top results.

A high-ranking neighbor can differ in literals, caller obligations or effect timing. In the sample, the two spectrometer methods have a matching process shape and different projections. Use [anti-unification](abstraction-pattern.md) to recover those differences. Automatic pairing requires exactly one same-profile definition. If several definitions qualify, supply the two symbols explicitly.
