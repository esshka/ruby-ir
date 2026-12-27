# Verification and development

The default test suite builds small Ruby programs in temporary directories. A fresh checkout needs no application, saved source tree, private database or report. See [setup](../README.md) for prerequisites.

## Run the workspace checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
ruby tools/verify_rows.rb
```

The Ruby check uses the release binary and the [walkthrough](walkthrough.md) source. The Rust tests include positive examples, changed programs that should produce witnesses and unsupported programs that must stop with a diagnostic. If a test runs from a temporary directory, its Ruby version manager can choose another runtime. Set `RUBY_IR_RUBY` to an absolute executable path or export the appropriate runtime version for the test process.

## What each layer checks

| Layer | Test evidence |
|---|---|
| Frontend and arena | [Prism bridge](../crates/prism/src/lib.rs) and [CLI pipeline](../crates/cli/tests/pipeline.rs) check binding identities, spans, captures, opaque nodes and lookup |
| Index | [Snapshot tests](../crates/store/tests/snapshot.rs) check transaction isolation and coherent reads. The pipeline checks warm scans, deleted files and rollback. |
| Soundness | [Mutation tests](../crates/cli/tests/soundness.rs) change one token and expect a visible difference. They also check name collisions, hidden writes, skipped files and encoding |
| Data flow | Pipeline cases cover branch guards, repeated activations, exits, symbolic terms and unsupported shapes |
| Arithmetic | Pipeline tests exercise conditional laws, inductive checks, witnesses, solver errors and bounded search |
| Review | [Git repositories](../crates/cli/tests/review.rs) with a base commit check moved and changed definitions, callers, skipped callbacks and the choice of revisions |
| Equivalence | [Two-index tests](../crates/cli/tests/equivalence.rs) compare traces, helper arguments and getter assumptions |
| Architecture | [Proposals](../crates/cli/tests/architecture.rs) check eligibility, cost deltas and source safety |
| Responsibilities | [Discovery](../crates/cli/tests/responsibilities.rs), [assignment](../crates/cli/tests/assignments.rs) and [simulation](../crates/cli/tests/simulation.rs) check memberships, placements and value routes |
| Abstractions | [Grouping](../crates/cli/tests/abstractions.rs) and [similarity](../crates/cli/tests/similarity.rs) test evidence, deterministic ranking and coverage |
| Patterns | [Pattern tests](../crates/cli/tests/pattern.rs) check repeated substitutions, lexical shadowing and replay |
| Realizations | [CLI tests](../crates/cli/tests/realization.rs) check alternate names, stale files, collisions, guard changes and patch eligibility |
| Lifetimes | [Direct IR comparisons](../crates/engine/tests/row_equivalence.rs) bypass rendering to distinguish delayed reads, changed result shapes and unknown sends |

Run a narrow test while making changes, then rerun the entire workspace. For instance, use `cargo test -p ruby-ir-engine --test row_equivalence` or `cargo test -p ruby-ir-cli --test realization`.

## Measure a local snapshot

The Python scripts use the standard library. Run these commands after the [walkthrough](walkthrough.md). The scripts check relations within the selected snapshot. They can run many queries over a large project. Keep the database unchanged for the duration of a measurement.

```sh
python3 tools/measure_v2.py "$DB"
for pass in block_flow provenance invariants architecture responsibilities assignments simulation abstractions
do
  python3 "tools/measure_$pass.py" "$BIN" "$DB"
done
```

`measure_v2.py` inventories methods, bindings, expressions and closures. A comparison with `--previous PATH` requires a v1 database and matching source manifests. Keep an old index separate and build the new one from source. A changed source set would confound the comparison.

The remaining checks validate graph and term references, classify unsupported methods and inspect structural relationships. They use different populations. A count over definitions with captured writes cannot be compared directly with a count over all indexed definitions. Report the denominator, snapshot and exclusion reasons. Keep project-specific reports and database files outside version control.

## Extending a pass

1. Start with a minimal synthetic Ruby input. Include a case that should work and an adjacent unsupported form.
2. Preserve source spans, lexical identities and the original term or graph. A projection can add evidence without discarding its origin.
3. Decide what the analysis observes. Document the assumptions and a concrete failure mode when an assumption is removed.
4. Test a mutation that changes only one observable. For instance, move consumption across cleanup without changing the helper name, or change an accumulated value without changing any external sends.
5. Specify resource limits and the reason returned when they are exceeded. An unsupported case must never appear as a successful proof.
6. Check the CLI envelope, deterministic output and read-only behavior. Update the relevant version when changing the public representation or analysis semantics.

For a new product capability, add acceptance cases describing the new output separately from regression checks for old callers. A refactoring proof alone cannot tell whether new behavior satisfies a requirement.
