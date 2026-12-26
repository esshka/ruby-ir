# Architecture measurements and proposals

A common reason to extract a calculation is that the caller mixes iteration policy, a numeric choice and an external effect. The [mixer](walkthrough.md) illustrates why moving the choice can improve local readability while adding a dependency and an interface.

## Measure the current method

```sh
"$BIN" --db "$DB" architecture "$M" | jq '.data.definitions[0].architecture'
"$BIN" --db "$DB" propose "$M" --stable-read demand |
  jq '.data | {helper, region, responsibility_boundary, ranking,
      variants:[.proposals[] | {strategy, status, architecture, safety}]}'
```

[Measurement](../crates/analysis/src/design/architecture/mod.rs) uses syntax, so repeated execution does not increase a count. A decision is a branch, short-circuit operator, conditional assignment or safe navigation. There is no extra point for method entry. `block_decisions` counts the subset inside closures. Method parameters exclude block parameters.

Input read sites count sends without arguments or a block directly to parameter bindings. A getter can still have effects. Constant receivers give direct class dependencies. Captured writes refer to outer lexical slots. State writes cover instance fields and setter syntax. Check unsupported expressions before relying on low counts.

## Find an extraction boundary

[Region recognition](../crates/analysis/src/design/architecture/extract.rs) looks for a supported conditional calculation with a single output consumed both by an external send and a carried update. It uses expression roots, local bindings and shared values. Two expressions that print alike do not establish a shared result.

In the sample, the guard and exit remain at the call site. The inner decision produces `dose`. It has two consumers, `log` and the subtraction. The same decision can move without transferring the responsibility for iteration.

## Generate and reparse

[The engine](../crates/engine/src/proposals.rs) checks the selected definition against the current file, validates the helper name and proposed location, constructs both sources in memory and parses them with Prism. It compares each resulting implementation against the original. Stale content, ambiguous ownership, unsupported syntax and name conflicts can prevent a proposal. Any indexed class, module or constant with the same last name segment is a conflict, because Ruby can find it through an enclosing module or an ancestor. The helper needs autoloading, so a project without `app/` gets no proposal.

* `pass_object` passes the receiver and available stock. It preserves the branch-dependent getter call.
* `pass_value` passes a scalar observation. This can shorten the trace and requires a stability contract when the second call matters.

The generated class name is a mechanical suggestion. Override it with `--helper DosePolicy.choose` if that is a better domain term. Inspect `helper_source`, `replacement` and any available `patch` before editing. The [comparison guide](behavioral-equivalence.md) applies one patch in a temporary copy and rechecks it independently.

## Compare alternatives

[Ranking](../crates/analysis/src/design/architecture/rank.rs) compares maximum decisions in one method, total decisions, number of methods, class edges, input read sites, helper parameters and helper input reads. For the mixer, three decisions in the caller become two in the caller and one in the helper. The total remains three. The extra method and class edge are real costs.

The strict set includes keeping the original and candidates preserved in the model. Candidates requiring an additional read contract have their own frontier. A proposed change dominates another only when it costs no more on every dimension and strictly less on at least one. Conditional or failed checks cannot enter the strict set on the strength of a favorable score.

`extraction_choices` further requires a lower maximum decision count without increasing the total. The resulting decision can be `keep`, `review_extraction` or `review_tradeoffs`. These are prompts for review. Decide whether the concept deserves a name, whether the interface is stable and whether the new dependency fits the application.
