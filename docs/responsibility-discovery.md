# Discovering responsibilities

A responsibility is a group of expressions connected by a computation, a control decision or a state transition. The graph describes what the method does. Naming a business concept and choosing its owner remain design decisions.

## Read the graph

Run the [walkthrough](walkthrough.md), then request a focused view.

```sh
"$BIN" --db "$DB" responsibilities "$M" |
  jq '.data.definitions[0].responsibilities |
      {status, units:[.units[] | {id,kind,roots}], boundaries, state_paths}'
```

The sample yields these units. IDs are local to the analyzed definition.

| Unit | Kind | Evidence |
|---|---|---|
| 0 | `state_seed` | Initialize stock from capacity |
| 1 | `iteration_source` | Obtain the pump collection |
| 2 | `iteration` | Activate the body for a pump |
| 3 | `skip_guard` | Skip nonpositive demand |
| 4 | `stop_guard` | Stop when stock is exhausted |
| 5 | `value_choice` | Choose the dose |
| 6 | `send` | Record the pump and dose |
| 7 | `captured_update` | Subtract the dose from stock |

## Partition the method

[Partitioning](../crates/analysis/src/design/responsibilities/partition.rs) assigns expressions to units. An outer iterator and its body have different roles. A conditional whose arms define one result can form a value choice. A guard that exits the activation has a control role. Nested operands remain connected to their enclosing expression. Preparation of a collection is traced through the local definitions actually read rather than proximity in the source.

[Graph construction](../crates/analysis/src/design/responsibilities/links.rs) restores relationships that a partition alone would hide.

| Edge | Meaning |
|---|---|
| `operand` | An expression supplies an operand to another unit |
| `data` | A possible definition reaches a read |
| `loop_carried` | A definition can reach a later activation |
| `activation` | A block depends on its invocation |
| `control` | Reaching the consumer requires a particular outcome |
| `may_precede` | Ordering evidence between operations that may execute in sequence |

Several different edges can connect the same pair. Keep their direction and reasons. A possible precedence edge does not assert that every activation executes both endpoints.

## Relate values to contracts

[Discovery](../crates/analysis/src/design/responsibilities/mod.rs) joins graph evidence with the provenance and invariant reports. For each modeled state slot, `state_paths` associates initial values, bound witnesses, decrement producers, send arguments and updates with the corresponding units. A shared step requires the same produced value to reach the external argument and the state transition under compatible control.

For the mixer, unit 5 consumes stock and the pump and defines one dose. Units 6 and 7 consume it. The boundary reports its roots, input and output bindings, value ID and contract roles. The guard on demand supplies bound evidence but remains outside the calculation. Pulling the log into the helper would change the effect boundary.

## Use in an agent

Start with the boundary and its immediate consumers. Include the controlling guards, the state path and unresolved stability groups. Fetch the underlying arena only when a particular binding or span is needed. A missing boundary can mean shape restrictions or incomplete reachability. Check limitations before concluding that a method has no cohesive responsibilities.

The cost depends on both expression count and definition-to-read pairs. Highly connected loops can generate many edges. The graph is intraprocedural and inherits the activation and reachability assumptions of [block flow](block-flow.md). Continue with [placement](responsibility-assignment.md) for individual units or [simulation](architecture-simulation.md) for a coordinated move.
