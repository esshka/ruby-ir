# Verifying loop invariants

The verifier asks whether a transition preserves a law for all modeled inputs and, separately, whether a violating execution can be reached from initialization. An inductive proof and a bounded search answer different questions.

## Run a check

Use the [walkthrough project](walkthrough.md) with Z3 in `PATH` or set `RUBY_IR_Z3` to its executable.

```sh
"$BIN" --db "$DB" verify "$M" --steps 4 --smt > "$LAB/proof.json"
jq '.data.definitions[0].verification.checks[] |
    {law, status, profiles:[.profiles[] | {profile, status, reason}]}' "$LAB/proof.json"
jq '.data.definitions[0].verification.checks[] | select(.law=="nonnegative") |
    .profiles[] | select(.profile=="nonnegative_initial") | .counterexample' "$LAB/proof.json"
```

`--steps` accepts 1 through 8 and defaults to 3. The bound limits the witness search. It does not limit a successful induction proof. The optional SMT transcript lets a reviewer inspect the individual obligations.

## From the recurrence to SMT

[The verifier](../crates/analysis/src/design/verify/mod.rs) selects a supported single carried integer recurrence. [The encoder](../crates/analysis/src/design/verify/encode.rs) translates the relevant provenance terms to integer and Boolean expressions. Compatible reads can become symbolic inputs, arithmetic becomes integer operations, comparisons become predicates and path choices become guarded expressions. Conditions for continuation determine which prefixes may reach another activation.

Only supported operations enter the formula. Multiple independent carried updates, unsupported arithmetic, arbitrary exits or opaque terms can yield a limitation. Integer semantics assume standard dispatch and exact operations. Floating-point rounding and custom numeric objects need separate reasoning.

## Assumption profiles

| Profile | Initial value constrained to be nonnegative | Compatible reads stable within each activation |
|---|---|---|
| `open` | No | No |
| `nonnegative_initial` | Yes | No |
| `stable_reads` | No | Yes |
| `contract` | Yes | Yes |

An equality assumption applies to observations within a group for a single activation. It does not force demands to be constant across the whole loop. Inspect `assumed_groups_in_stable_profiles` before accepting the contract.

## Induction and reachability

[Proof construction](../crates/analysis/src/design/verify/proof.rs) first asks whether a negative initial state exists. It then asks whether a nonnegative state can reach a negative successor. Only if both queries are unsatisfiable may another proof rely on nonnegativity at an arbitrary loop head.

For each step law the solver searches for a legal transition satisfying the negation of that law. If no such transition exists under the profile, the law is proved in the model. Conservation introduces the sum of decrements. The base has sum zero. Adding the decrement to the sum while subtracting it from the state preserves the combined total.

A satisfying arbitrary transition may be unreachable from the actual initial state. The witness search therefore connects the initial value to successive frames, constrains continuing edges and checks for a violation at a reachable prefix. It records the values needed to replay the path. Failure to find a witness within the bound does not close an unsuccessful proof.

## Results for the synthetic mixer

| Law | open | nonnegative_initial | stable_reads | contract |
|---|---|---|---|---|
| Step balance | proven | proven | proven | proven |
| Conservation | proven | proven | proven | proven |
| Decrement bounds | violated | violated | violated | proven |
| Nonincreasing state | violated | violated | violated | proven |
| Nonnegative state | violated | violated | violated | proven |

For example, with initial stock 1, observations 1, 1 and 2 pass the guard, select the demand arm and produce stock −1. The balance identity still holds. A solver can return different numbers for the same violation. Test the equations and guards when replaying a witness.

A top-level `conditional` law holds under added assumptions. Inspect each profile for `proven`, `violated` or `unknown`. A missing solver, a timeout, an unsupported term or an exhausted budget must not be treated as success. [The Z3 adapter](../crates/engine/src/z3.rs) uses a local SMT-LIB subprocess with a one-second check timeout and a process time limit. Review changes to the assumptions whenever the source snapshot changes.
