# Value provenance and symbolic propagation

A reaching definition answers which write might have supplied a read. A provenance term also records how the value was produced, on which path and from which previous state. This is the bridge between [block flow](block-flow.md) and [candidate invariants](invariants.md).

## Inspect the recurrence

Run the [walkthrough](walkthrough.md) first.

```sh
"$BIN" --db "$DB" provenance "$M" --iterations 2 > "$LAB/values.json"
jq '.data.definitions[0].provenance |
    {status, events, loops:[.loops[] | {selector, slots, outcomes, preview_limitation}]}' "$LAB/values.json"
```

The response separates the following structures.

| Field | Meaning |
|---|---|
| `values` | A directed acyclic graph of symbolic terms, referenced by value ID |
| `events` | Observations or writes with expression, control node, guard and scope context |
| `loops` | Activation summaries, carried slots, guarded outcomes and optional previews |
| `model` | Assumptions used by this analysis |

Use source spans to explain a term. A value ID and an expression ID have different namespaces. The same syntax can contribute to multiple values during a preview.

## Building the graph

[Propagation](../crates/analysis/src/block_flow/provenance/propagation.rs) tracks a symbolic environment indexed by binding and a guard describing when that environment applies. A literal or parameter introduces a leaf. An assignment records both the evaluated value and the written slot. Calls preserve their receivers and argument values. An arbitrary getter can yield a new observation on each evaluation.

A branch refines the incoming guard. At a join, values from different paths can be represented by a guarded `phi`. Choosing either arm unconditionally would erase a possible execution. Guards themselves are terms, including conjunction, disjunction and truth tests. Mutually exclusive paths can therefore share a predecessor without merging their observations.

For an iterator, a symbolic `current` term represents the value at the start of an arbitrary activation. It breaks the apparent cycle between a loop head and a later update. [The loop summary](../crates/analysis/src/block_flow/provenance/mod.rs) connects the recurrence outside the value DAG.

| Slot field | Question |
|---|---|
| `initial` | Which value is available before the first activation? |
| `current` | What represents the state entering this activation? |
| `next` | What state can travel along a repeat edge? |
| `after` | What reaches the enclosing scope after the iterator resumes? |

`next` in this table is a state term. A Ruby `next` statement is one possible control outcome producing that term. A `break` reaches the continuation and cannot supply another activation. An empty collection can preserve the initial value without entering the body.

## One activation in detail

Write `s` for entering stock and `d1`, `d2`, `d3` for successive observations of the same pump. These symbols need not be equal.

```text
d1 <= 0                    skip, stock stays s
d1 > 0 and s == 0          stop, stock stays s
d1 > 0 and s != 0          dose = (s >= d2) ? d3 : s
                           emit the dose
                           stock becomes s - dose
```

A downstream analysis can now ask whether the emitted amount and the subtraction refer to the same value ID. The earlier decision and the later assignment still have distinct observation IDs. Preserving the first relationship does not justify equating the second pair.

## Preview versus summary

The default query returns the recurrence. `--iterations 1` through `8` requests a bounded preview with fresh activation inputs. A preview is useful for showing data movement between iterations, while an induction proof uses the symbolic transition. A preview limitation such as `nested_iterator` should be reported independently of facts already available in the summary.

Budget limits, unsupported syntax and unknown iterator contracts can stop propagation. Check status before dereferencing IDs. Use [the graph checks](verification.md) to verify that terms reference consistent predecessors and loop slots. Avoid interpreting a missing preview as an empty collection.
