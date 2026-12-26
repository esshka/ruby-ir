---
name: ruby-refactor
description: Evaluate Ruby refactorings using ruby-ir. Find shared behavior, compare responsibility boundaries, check loop laws and investigate changes to effect order or value lifetimes.
---

# Review a refactoring

Start in the Ruby application. Use `ruby_ir_stats` or `ruby-ir stats`, then `ruby_ir_index` or `ruby-ir index .` if needed. Keep the database private. Preserve the baseline before changing code when comparing two versions.

Use `ruby_ir_analyze` with a qualified `symbol` and the relevant `analysis`. The CLI equivalent is `ruby-ir <analysis> 'Owner#method'`.

- For a calculation, inspect `responsibilities`, `invariants` and `verify`. Use `propose` for supported allocation loops. A stable getter is an extra assumption. Explain it before relying on a conditional result.
- For moving state and operations together, inspect `abstractions` and `simulate`. Trace any crossing guard, callback and shared value. A simulation alone cannot prove equivalence.
- For duplication, use `similar-abstractions`, then `ruby_ir_pattern` with `left` and either `right` or a unique matching `candidate`. Set `realize` to true for supported row scans. CLI equivalents are `ruby-ir pattern 'A#one' 'A#two'` and `ruby-ir realize 'A#one' 'A#two'`.
- For two indexed revisions use the CLI, for example `ruby-ir --db before.sqlite3 compare 'Mixer#dispense' --against after.sqlite3 --helper MixerAllocation.dose`. Keep each index tied to its own source root.

Inspect `/ranking` or `/variants/0/verification` via `pointer` when a pair result is omitted. Look at counterexamples before costs. Report the first changed event, the outcome, the profile and the limits of the model. A bounded match supports review only. Treat generated diffs as untrusted suggestions. Apply one alternative only within the requested scope and run the affected project tests.
