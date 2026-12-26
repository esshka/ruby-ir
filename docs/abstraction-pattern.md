# Abstraction Pattern IR and anti-unification

Similarity finds a useful pair. Anti-unification constructs an ordered term that can reproduce both normalized definitions by substituting different values for its variables. This tells an agent what must be preserved together.

## Request a whole-method pattern

Run the [walkthrough](walkthrough.md) and inspect both the structural report and the substitution evidence.

```sh
"$BIN" --db "$DB" pattern "$L" "$R" > "$LAB/pattern.json"
jq '.data.pattern | {version,root,metrics,variables,links,result_flow,replay,review}' "$LAB/pattern.json"
"$BIN" --db "$DB" pattern "$L" --candidate 1 | jq '.data.selection'
```

The optional candidate identifies a source abstraction. [Pair selection](../crates/engine/src/pattern.rs) requires a unique same-profile neighbor in automatic mode. Explicit mode accepts two symbols and checks definition identity. The comparison includes the full method, even when a smaller group led to the choice of neighbor.

## Terms and lexical scope

[Normalization](../crates/analysis/src/design/pattern/terms.rs) builds ordered trees over interned terms. A node's head describes the constructor and relevant attributes. Its children represent the nested terms. Interning shares structurally identical terms while occurrence evidence retains paths back to source positions.

| Constructor | Relevant information |
|---|---|
| Scope and sequence | Scope kind, parameter roles, defaults and ordered body |
| Local read or write | Relative lexical depth and slot in the declaring scope, plus write operator where applicable |
| Literal or group | Form, token or ordered elements |
| Send | Selector, receiver presence, arity, safe navigation, setter and block shape |
| Branch or jump | Predicate and branch sizes, or exit kind and arguments |
| Hole | Variable ID with a left and a right substitution |

Renaming `readings` to `points` need not break the shared shape. Resolving a reference to a shadowing parameter instead of an outer local changes its lexical coordinates. This distinction prevents a rename from hiding a changed capture.

## Join the two trees

[The builder](../crates/analysis/src/design/pattern/mod.rs) descends through equal heads with equal child counts. It joins corresponding children in order. When the constructors differ it creates a variable for the mismatched subtrees. A mismatch between block sends covers the whole invocation so the selector, yielded arity and block body vary together.

The reuse key includes both lexical scopes and both substitution term IDs. A repeated pair in the same scope pair can reuse one variable. Each occurrence still records its path and [source evidence](../crates/analysis/src/design/pattern/evidence.rs). A repeated hole constrains all its occurrences to accept the same substitution for that side.

## Interpret the sample

```text
accumulator = H0
initialize cursor and open the device stream
for each sweep
    advance cursor
    skip earlier positions
    on the requested position
        H1
        stop
return accumulator
```

| Variable | Bands | Coordinates |
|---|---|---|
| H0, assigned value | Empty array | Array containing the origin point |
| H1, block call | Append each measured level | Append each sample together with its axis |

The `result_receiver` link connects the initializer to the receiver mutated in the action. A transformation must pass the same accumulator to the correct projection. Independent substitutions that accidentally pair the wrong seed and action can remain syntactically valid.

The sample shares 25 expression positions, including two default expressions. Both sides have two single-use variations. `replay` compares each instantiated root with its own normalized source root. Replay establishes reconstruction of the normalized trees. It leaves `behavior` as `unverified` because dynamic dispatch, effects, comments and exact formatting are outside that equality.

The pass accepts at most 4,096 expressions per definition and a traversal depth of 64. Unsupported shapes or exhausted budgets are reported. A valid pattern may still lack a renderer. See [pattern realization](pattern-realization.md) for the narrower preconditions for editing.
