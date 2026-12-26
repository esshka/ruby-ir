# Turning a pattern into Ruby implementations

A [shared pattern](abstraction-pattern.md) identifies which terms vary. A realization decides who owns the accumulator, where iteration runs and when the projection consumes the selected value. Those choices change the interface available to future features.

## Generate the five variants

Run the [walkthrough](walkthrough.md) first. Generation uses the current source file and the same Prism frontend as the index. This command does not use Z3.

```sh
"$BIN" --db "$DB" realize "$L" "$R" > "$LAB/variants.json"
jq '.data | {status,reason,pattern,baseline,ranking,
    variants:[.variants[] | {strategy,status,behavior,costs,delta}]}' "$LAB/variants.json"
jq -r '.data.variants[] | select(.strategy == "yield_row") |
       [.wrappers[], .support] | join("\n\n")' "$LAB/variants.json"
```

You can also supply `--candidate 1` in place of the second symbol for the sample. If multiple definitions share the requested profile, name both methods explicitly.

## Recognize a supported shape

[Recognition](../crates/analysis/src/design/realization/recognize.rs) follows ordered terms, lexical slots, operator kinds and hole evidence. For this version the two methods have three simple positional parameter roles, initialize a fresh literal array, start a counter at zero and call the same loader with the first and third arguments. The second argument supplies the target position.

A synchronous `each` increments the counter by one, skips earlier positions and executes the projection on equality before breaking. The result is the original accumulator. One block appends a single item, the other appends an item and its index as a pair. The `result_receiver` link must bind each mutation to the right seed. A different guard in both sources can still be a valid common pattern while failing this recognition rule.

The source editor requires adjacent instance definitions in the same file and owner with compatible indentation, simple signatures and supported single-line substitutions. It checks the original spans, guards against stale source and rejects unsupported comments or intervening declarations. These restrictions let it preserve the surrounding file.

## Review ownership and lifetime

[Rendering](../crates/analysis/src/design/realization/render.rs) uses names from the source, the original public signatures and the exact seed and action fragments.

| Strategy | Accumulator | Where the selected row is consumed |
|---|---|---|
| `extract_method` | The wrapper passes a fresh seed into a helper | Helper yields both accumulator and row before breaking |
| `yield_row` | Each wrapper keeps its own result | A caller block consumes the single yielded row during iteration |
| `return_row` | Each wrapper keeps its own result | Helper returns a zero-or-one-element array for later traversal |
| `reader_object` | The wrapper owns the result and loads the stream | A private nested reader stores stream and position and yields the selected row |
| `projection_strategy` | A projection module supplies the seed and append operation | A common helper invokes the selected projection inside the iterator |

A zero-or-one-element array distinguishes the absence of a match from a match containing a null value. It also retains a reference beyond the callback. Even an apparently convenient return type can change the source contract.

For the spectrometer, `yield_row` produces a private `with_band_row` helper. Both entries still show what the result means. A reader object can make sense if selection policy evolves independently of loading. Separate strategies add dispatch and definitions but make the association between each initializer and projection explicit.

## Validate before exposing a patch

[The engine](../crates/engine/src/realization.rs) constructs alternative full files in memory. For each candidate it checks generated names, reparses with Prism, resolves the expected symbols, compares entry signatures, checks both substitutions, counts loader sites and checks the [selection protocol](../crates/analysis/src/design/realization/check.rs). The checks include argument order, row binding, increment, skip, selection and break.

The [bounded verifier](row-equivalence.md) then interprets the original and candidate arenas independently. Only `bounded_equivalent` admits a candidate for review and ranking. `behavior_changed` carries a counterexample. `unverified` indicates incomplete execution. A structural failure gives `blocked`. If the pair is unsuitable, the whole query can be `skipped`. Read the individual verdict even when the outer query says `evaluated`.

## Compare the costs

[Measurement](../crates/analysis/src/design/realization/mod.rs) covers the two entries and all added definitions. The sample produces the following static counts.

| Strategy | Definitions | Decisions in entries / total | Helper parameters | Captured slots | New constants | Calls | Yields |
|---|---:|---:|---:|---:|---:|---:|---:|
| keep | 2 | 4 / 4 | 0 | 6 | 0 | 12 | 0 |
| extract_method | 3 | 0 / 2 | 4 | 5 | 0 | 10 | 1 |
| yield_row | 3 | 0 / 2 | 3 | 4 | 0 | 10 | 1 |
| return_row | 3 | 0 / 2 | 3 | 5 | 0 | 13 | 0 |
| reader_object | 4 | 0 / 2 | 2 | 4 | 1 | 13 | 1 |
| projection_strategy | 7 | 0 / 2 | 8 | 6 | 2 | 12 | 0 |

Captured slots count distinct outer bindings per method, summed across methods. Helper parameters include the parameters of added methods and constructors. Calls count static sends. Yields have their own column. None of these values measures execution time.

The frontier minimizes all eight dimensions. In this sample `yield_row` dominates `extract_method` on helper parameters and captures with the remaining measures tied. Keeping the original, the visitor, the reader and the projection strategy each have a tradeoff. `return_row` is excluded by behavior before ranking.

## Inspect a single diff

```sh
jq -er '.data.variants[] | select(.strategy=="yield_row" and .status=="review") |
        .patch // empty' "$LAB/variants.json" > "$LAB/visitor.patch"
git -C "$SRC" apply --check < "$LAB/visitor.patch"
```

A variant is blocked if its helper or constant name already occurs in the file or in the index. Strategies with a private helper are also blocked if the file passes names to `module_function`. The index cannot see names that a macro creates in another file.

Each diff assumes the same original file. Review one alternative at a time. Check constant visibility, method overrides, loading conventions, stack-sensitive behavior and application tests. If the caller needs a new capability, use the boundary as a design option and test the [new feature](feature-development.md) against its own requirements.
