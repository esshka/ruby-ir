# Effects, simplification and invariant discovery

The [mixer](walkthrough.md) repeatedly calls `pump.demand`. Replacing the conditional dose with a minimum looks reasonable. The replacement is justified only under specific numeric and observation contracts. Three passes separate evidence, candidate rewrites and candidate laws.

```sh
"$BIN" --db "$DB" effects "$M" | jq '.data.definitions[0].effects'
"$BIN" --db "$DB" simplify "$M" | jq '.data.definitions[0].simplify.rewrites'
"$BIN" --db "$DB" invariants "$M" | jq '.data.definitions[0].invariants.discoveries'
```

## Effects and stability

[Effect analysis](../crates/analysis/src/design/effects.rs) inventories visible state writes, dynamic sends and lexical dependencies. An explicit setter or an instance variable assignment gives direct evidence. The absence of a direct write leaves open effects in callees. Receiver previews and matching selectors are hints for lookup. Runtime dispatch may depend on inheritance, an included module or a changed receiver.

A candidate stability group relates observations of the same selector on a compatible receiver inside an activation. Inspect the receiver binding, source lines, value IDs, possible definitions, barriers and blocking symbols. A matching definition can expose a write that contradicts the proposed assumption. An incomplete catalog cannot certify purity. A callee below the lookup depth gives the status `incomplete_lookup`.

For `demand` the sample has three sites. A valid stability contract would require the same dispatch, the same result within one activation, no observable effects of extra calls and no intervening mutation that changes the answer. A different pump on the next activation can have a different demand. A method that consumes a queue, increments a counter or consults changing external state is a poor candidate even when the calls look identical.

## Simplifying without losing evidence

[The simplifier](../crates/analysis/src/design/simplify.rs) emits rewrites over provenance IDs. Consumers can inspect the source term, operands, supporting comparison, stability groups and requirements. The original term graph remains available.

* `assignment_value` follows an assignment to its value for reasoning about expressions. The write remains in the effect history.
* `complementary_paths` recognizes alternatives controlled by complementary predicates.
* A conditional `min` rewrite can describe a choice between the compared operands under exact ordered arithmetic and standard numeric dispatch. Repeated observations also require the appropriate stability evidence.

The expression `s >= d2 ? d3 : s` equals `min(s, d2)` when the two demand observations agree and the numeric contract holds. With `s = 7`, `d2 = 2` and `d3 = 9`, the original expression yields 9. A cached minimum yields 2. Even two equal final values can hide a changed count of effectful sends.

## How laws are discovered

[Discovery](../crates/analysis/src/design/invariants.rs) follows each supported carried slot through guarded outcomes. It relates an update to the current state and the term subtracted from it. A path preserving state has an effective decrement of zero. Branch evidence and repeated observations can strengthen a proposed bound while adding prerequisites.

Let `s` be the incoming value, `a` the decrement, `t` the outgoing value and `s0` the initial value.

| Candidate | Relation | Evidence to inspect |
|---|---|---|
| `step_balance` | `t + a = s` | Subtraction or an unchanged path |
| `conservation` | `after + Σa = s0` | The step equation across the whole path |
| `decrement_bounds` | `0 ≤ a ≤ s` | Lower and upper bounds, including any stability requirement |
| `nonincreasing` | `t ≤ s` | A nonnegative decrement |
| `nonnegative` | `t ≥ 0` | A sufficient initial bound and an upper bound on the decrement |

Read `requires` together with the supporting transition and guard. A balance identity can survive a negative result. Conservation alone therefore cannot justify a nonnegative final state. To distinguish a derived candidate from a proved law or a concrete failure, continue with [verification](invariant-verification.md).
