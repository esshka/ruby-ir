# Bounded verification of iterator lifetimes and effect order

Two methods can return the same array while interacting differently with the data source. A spectrometer can reuse a buffer as soon as its callback returns. Extracting a helper that returns the buffer extends the time at which a consumer needs it. The distinction matters both when restructuring existing readers and when [adding a feature](feature-development.md) that consumes a sweep.

## Inspect a counterexample

Run the [walkthrough](walkthrough.md) first. The `realize` query generates and checks the alternatives in one pass.

```sh
jq '.data.verification_model' "$LAB/variants.json"
jq '.data.variants[] | select(.strategy=="return_row") |
    .verification.methods[] | select(.symbol | endswith("#coordinates")) |
    .profiles[] | select(.profile=="borrowed") |
    {row_path,differences,invalid_reads,example:.witnesses.outcome}' "$LAB/variants.json"
```

The verifier receives the original definitions, the candidate definitions parsed from the actual generated file and the name of the source loader. Strategy names are absent from its inputs. The [structural checks](pattern-realization.md) establish the supported shape before verification. A correct shape alone leaves timing unresolved.

## Machine state and identity

[The interpreter](../crates/analysis/src/design/realization/equivalence/execute.rs) runs both programs on identical model inputs in separate machines. Each run has fresh frames, heap objects, iterator state, an event log and an execution budget.

| Representation | Semantics |
|---|---|
| Frame | Definition, optional caller block and slots indexed by lexical binding ID |
| Block | Reference to its defining frame and scope. Invocation rebinds the block parameters. |
| Array | Handle into the current heap. Passing the handle through a helper preserves aliases. |
| Source | Result of the modeled loader with distinct device and mode argument tokens |
| Row | Identity of one activation, carried intact through arguments, storage and retrieval |
| Cell | Unique origin given by the one-based row number and zero-based column |
| Reader | One fresh instance with fields initialized by the generated constructor |
| Projection | Dispatch to the corresponding generated singleton method |

A block passed to a helper continues to see the defining frame's local accumulator. A write through a passed array handle updates that same object. On return the interpreter materializes its contents recursively. Heap indices are local implementation details. Two machines can allocate objects in different orders and still have equal results.

The interpreter evaluates supported arguments in order, chooses branches, propagates jumps and resolves generated helper calls. It supports the integer comparisons and compound increment used by the scanner. A missing binding, unknown send, unresolved helper or unsupported operation stops the profile. An unknown operation cannot silently pass as a pure call.

## Lifetime profiles

`Source#each` activates one row at a time. The machine records entry, invokes the block and releases that row even if control leaves through `next`, `break` or an exception.

* A normal exit or `next` allows another activation.
* A `break` completes the current scan and resumes its caller.
* An exception propagates after release. An error in cleanup replaces the previous outcome.

A row read first records the iterator selector. If that row is no longer active, the machine marks a late attempt. Under `owned` the stable row is still usable. Under `borrowed` the read fails with `expired_row` before the first cell is delivered. Both profiles assume extracted cell values remain stable after release.

| Implementation | Representative path of a selected row |
|---|---|
| Original | `acquire → read → release` |
| Helper yielding the row, with or without the accumulator | `acquire → yield → read → release` |
| Reader object | `acquire → yield → read → release` |
| Projection module | `acquire → pass_argument → read → release` |
| Buffered return | `acquire → buffer → release → retrieve → read` |

The path explains the transport of a value. It is separate from the external trace. Internal helper calls can change without changing observable behavior. `row_path.source` and `row_path.consumer` retain the method symbol, local expression ID and line of the first observed read scenario. Candidate lines refer to the generated file.

## Observations

The ordered event log includes the loader arguments, row entries, calls to `each` or `each_with_index` on a row, cell deliveries and releases. A failed read still counts as an attempt. Outcomes are a returned value or a modeled exception category. The direct comparison uses all positions, argument values, duplicates and trace length.

```text
events_match  = original.events == candidate.events
outcome_match = original.outcome == candidate.outcome
valid_use     = owned or no late candidate read
match         = events_match and outcome_match and valid_use
```

A late read in the original gives `source_outside_lifetime`. In this sample every original read occurs within its activation. The JSON fields `effect_differences` and `outcome_differences` count overlapping sets. `differences` counts their union together with invalid uses. `first_event_difference` gives the length of the common prefix, or null when the events match.

For a one-cell sweep, the following histories first differ at zero-based event 2.

```text
original    load → enter(1) → each(1) → cell(1,0) → release(1)
owned       load → enter(1) → release(1) → each(1) → cell(1,0)
borrowed    load → enter(1) → release(1) → each(1) → raise expired_row
```

The owned read produces the same array but exposes the reordered cleanup. The borrowed read changes the result too. For `coordinates`, the corresponding attempted operation is `each_with_index`.

## Finite test domain and fault injection

[The comparison driver](../crates/analysis/src/design/realization/equivalence/mod.rs) enumerates 77 cases per entry and profile. The first 72 combine 0 through 3 rows, requested positions −1 through 4 and widths 1, 0 and 2. Every row in a case has the same width. The values identify their origin, so a swapped pair or incorrect cell is detectable. Payloads do not influence branching in this pattern.

Five additional inputs have two rows of width two and select position one.

| Fault | Injection point |
|---|---|
| `load` | Before the source becomes available |
| `read` | Before the first cell is delivered |
| `after_cell` | After projecting the first cell |
| `release` | During cleanup |
| `read_and_release` | Both before reading and during cleanup |

In the last case the original attempts to read, raises and then fails in cleanup. The delayed variant fails in cleanup before even attempting to read. Both end with `release_error`. The difference is visible in the trace. The report retains the first distinguishing case in each category under `witnesses.order`, `outcome`, `exception` and `cleanup` where applicable. It does not attempt global minimization.

## Verdict and reproduction

There are 308 comparisons per strategy. For the walkthrough, the four synchronous variants match in all cases. The buffered return differs on 22 inputs per method and profile. Across both entries and profiles this gives 88 trace differences. Of these, 40 also change the outcome. Under the borrowed profile, two cleanup faults prevent the delayed read altogether, leaving 20 invalid reads per entry.

| Verdict | Consequence |
|---|---|
| `bounded_equivalent` | All required profiles matched. A review patch and structural ranking are available. |
| `different` | A completed profile has a counterexample. No patch or ranking entry is available. |
| `unknown` | At least one profile could not finish and no completed profile found a difference. The report preserves the reason. |

A counterexample on one entry takes precedence over an inconclusive profile on the other. The original pattern remains behaviorally unverified in the `pattern` command. The verdict applies to an actual implementation.

[The independent Ruby check](../tools/verify_rows.rb) reads the synthetic spectrometer from the walkthrough and indexes it in a fresh temporary directory. It executes the trusted sample and generated variants with real Ruby blocks and `ensure`. Run this check only on a trusted checkout and binary. The normal CLI never executes application methods.

```sh
ruby tools/verify_rows.rb | jq '{comparisons,differences}'
```

For each method and profile the check builds records of the form `[[rows,start,width,fault],events,outcome,late]`. It compares the digest of the ordered JSON records with the Rust baseline and candidate digests, then checks counters and patch eligibility. Rust compares the observations directly. The digests provide a compact cross-runtime check.

The model assumes explicit positional arguments, synchronous iteration, stable dispatch, ordinary arrays and integers, fresh results and unobserved helper allocations. It excludes reflective access, autonomous callbacks, arbitrary application failures, stack inspection, exception cause chains and mutable cell reuse. The execution budget is 4,096 expression evaluations with a result nesting guard at depth 32. A successful bounded comparison leaves the general case open.
