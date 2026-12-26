# Comparing a helper extraction

The `compare` command checks an allocation loop across two indexed revisions. It asks whether the same input and the same observations can produce a different exit, carried value or effect history. For changes to an iterator's lifetime, see the separate [row model](row-equivalence.md).

## Prepare a second snapshot

After the [walkthrough](walkthrough.md), ask the generator for a patch and inspect the proposed helper. The following commands apply the selected diff only to a disposable copy. They require `git`, `jq` and Z3.

```sh
"$BIN" --db "$DB" propose "$M" --stable-read demand > "$LAB/proposal.json"
jq -er '.data.proposals[] | select(.strategy=="pass_object") |
        .patch // empty' "$LAB/proposal.json" > "$LAB/extract.patch"
HELPER=$(jq -r '.data.helper' "$LAB/proposal.json")
cp -R "$SRC" "$LAB/revised"
git -C "$LAB/revised" apply --check < "$LAB/extract.patch"
git -C "$LAB/revised" apply < "$LAB/extract.patch"
"$BIN" --db "$LAB/revised.sqlite3" index "$LAB/revised"
"$BIN" --db "$DB" compare "$M" --against "$LAB/revised.sqlite3" --helper "$HELPER" --smt > "$LAB/compare.json"
jq '.data | {comparison, safety}' "$LAB/compare.json"
```

The source and candidate keep the same entry symbol. The optional `--helper` names a single static class method for inlining on the candidate side. If you are comparing two direct implementations, omit it. The snapshots must contain unambiguous definitions and compatible supported loop shapes. The query reads the indexes without executing the application.

## Relational execution

[The comparison pass](../crates/analysis/src/design/compare/mod.rs) checks the prefix and identifies the carried slot. Each side starts with a shared symbolic state and item. [The executor](../crates/analysis/src/design/compare/execute.rs) forks at supported branches and tracks the path condition, local values, ordered observations, writes and exit. Actual arguments are evaluated at the call site before the helper receives its parameter values.

In the strict model, successive observations of the same getter can differ. Corresponding observations use the same symbolic inputs across the two programs. [The relational check](../crates/analysis/src/design/compare/relational.rs) pairs paths and asks Z3 whether both guards and a difference can hold together. A mismatch on an infeasible path cannot serve as a witness.

| Obligation | What could go wrong |
|---|---|
| `control` | An activation that should stop could repeat |
| `carried_value` | A helper could use the wrong operand or subtract twice |
| `effects_and_writes` | The logged dose, a write or the order of effects could change |
| `ordered_trace` | Caching or moving a getter could change the order or number of observations |

A single transition suffices only under the supported composition assumptions. The initial state must agree, corresponding activations must preserve the relation and exits must agree. Repeated application then preserves the modeled history through any common finite input prefix.

## Passing a receiver versus a value

Passing the pump allows the helper to issue a second demand query inside the chosen branch. Passing the already observed demand caches that read. With stock 1 and observations 1, 1 and 2, the original can emit 2 and leave −1. The cached implementation emits 1 and leaves 0.

`--stable-read demand` asks a second question. Assume the selected getter has stable results and no observable effects during one activation. The additional comparison can equate those observations and disregard that getter's trace entries. All other effects still matter. The strict report remains available alongside the conditional result.

## Refactoring safety

[Safety assessment](../crates/analysis/src/design/compare/safety.rs) connects equivalence to the original verification report.

| Comparison | Decision | Interpretation |
|---|---|---|
| `equivalent_in_model` | `preserved_in_model` | The strict obligations hold under the model assumptions |
| `conditional` | `requires_read_contract` | The additional getter contract is essential |
| `different` | `behavior_changed` | There is a distinguishing case |
| `unknown` | `unverified` | A required check could not be established |

Only relevant proven properties of the carried value and effective decrement can transfer. Preserve the original profiles and any new getter assumption. A change that accidentally prevents negative stock can still be behaviorally different.

The supported fragment is a single terminal `each` with one carried value, integer arithmetic, supported observations and at most one explicit helper level. The model assumes stable external dependencies and resolution of the named helper. Dispatch overrides, arbitrary exceptions, persistence, stack inspection and effects of loading the helper need review. Use the [mutation tests](../crates/cli/tests/equivalence.rs) to understand rejection and witness cases.
