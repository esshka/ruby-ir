# Simulating architectural changes

Moving the dose calculation and moving ownership of stock have different consequences. The first move adds a call. The second must also explain who initializes the new state, who decides to stop and how the recorded dose reaches the update. Simulation projects a [responsibility graph](responsibility-discovery.md) onto proposed owners without rewriting source.

## Inspect the built-in scenarios

Use the [walkthrough](walkthrough.md) to build a sample index.

```sh
"$BIN" --db "$DB" simulate "$M" > "$LAB/plans.json"
jq '.data.definitions[0].simulation |
    {target, allocation, scenarios:[.scenarios[] | {plan,status,metrics,blockers}]}' "$LAB/plans.json"
```

[Shape recognition](../crates/analysis/src/design/responsibilities/simulation/shape.rs) relates an initial binding, activation, guarded calculation, external effect and update. It requires matching shared-step and boundary evidence. The recognized unit IDs determine the built-in scenarios.

| Plan | Moved units in the mixer | Stock owner | Coordination required |
|---|---|---|---|
| `keep` | None | Caller | Original sequence |
| `stateless_calculation` | 5 | Caller | Pass stock and pump, return the dose |
| `stateful_allocation` | 0, 4, 5, 7 | Target | Initialize once, expose the stop decision, route the same dose back for the update |
| `allocation_process` | 0, 2, 3, 4, 5, 7 | Target | Let the target drive iteration and invoke the caller's logging effect |

A moved initialization can still require the caller to read the original capacity. A process can own the loop while leaving the actual effect outside. Look at the schedule rather than inferring the interface from membership alone.

## Recompute the cut

[Projection](../crates/analysis/src/design/responsibilities/simulation/projection.rs) assigns an owner to each unit. An edge stays internal when its endpoints share an owner. Otherwise it crosses the cut. Grouping crossings by kind distinguishes a repeated state dependency from a scalar argument, control decision or ordering dependency. Several edges can connect one pair of units.

The synthetic sample illustrates why the edge count needs interpretation.

| Scenario | Internal edges | Crossing edges | Crossing repeat edges | Interfaces | Callbacks |
|---|---:|---:|---:|---:|---:|
| Keep | 34 | 0 | 0 | 0 | 0 |
| Calculation | 19 | 15 | 4 | 1 | 0 |
| Stateful | 21 | 13 | 0 | 4 | 0 |
| Process | 26 | 8 | 0 | 3 | 1 |

Each row accounts for the same 34 original edges. Moving the process brings repeat edges inside the new owner, but introduces a callback. Whether the callback is acceptable depends on effect ordering and application conventions.

## Check value routes and state

Inspect `interfaces` for the proposed boundary and `transfers` for values crossing it. Follow `amount_path` from decision through emission and update. The same symbolic dose must survive each handoff. A missing value route can block a plan even if its cut appears small.

The state report locates the initializer, readers, writer and outcome values. On a skip or stop, stock remains unchanged. On a normal path the recorded and subtracted amounts must agree. `split_guards` highlights decisions whose dependencies cross the boundary. `obligations` lists assumptions still requiring review. A graph projection retains `behavior: unverified`.

## Try a custom placement

Use IDs from the current report. For this exact sample, stock is binding 1.

```sh
"$BIN" --db "$DB" simulate "$M" --target Reservoir \
  --move-units 0,4,5,7 --move-state 1 |
  jq '.data.definitions[0].simulation.scenarios[-1] | {plan,status,blockers,interfaces,state}'
```

`--move-units` takes comma-separated unit IDs. `--move-state` takes a binding ID, not a unit ID. Review the [scenario checks](../crates/analysis/src/design/responsibilities/simulation/mod.rs) when a request is rejected. Missing initialization, an absent writer, incompatible state readers and an unsupported schedule need an explicit design decision. The engine does not manufacture an accessor to make an invalid plan appear viable.
