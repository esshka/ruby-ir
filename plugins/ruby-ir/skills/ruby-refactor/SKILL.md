---
name: ruby-refactor
description: Plan, review or implement Ruby refactorings. Use ruby-ir to check extractions, duplicated loops, state moves, effect order and value lifetimes.
---

# Preserve observable behavior

Query the behavior at risk. Stop when the evidence supports a decision or identifies the test you need.

Use MCP or the CLI at the Ruby root. Reuse a current snapshot. If unsure, refresh with `ruby_ir_index {}` or `ruby-ir index .`. Stats cannot detect edits. If `skipped` is nonzero, check `ruby_ir_stats {"diagnostics":true}` or `ruby-ir diagnostics` before inferring absence.

## Choose by risk

- **Extract a calculation or cache a getter.** Use `ruby_ir_analyze` with `symbol` and `analysis: "effects"`. Check read counts, order and assumptions. For repeated reads in a known unique method use `pointer` set to `/definitions/0/effects/stability_groups`.
- **Change a loop update.** Use `invariants` to discover a law or `verify` to check a supported recurrence. Use `propose` for allocation extractions. Turn counterexamples into tests.
- **Move state.** Use `responsibilities` for crossing dependencies or `simulate` to evaluate a proposed move.
- **Share a traversal.** For a known pair go directly to `ruby_ir_pattern`. Supply `left` and either `right` or a unique matching `candidate`. Use `similar-abstractions` only to find an unknown partner.

For supported row scans, request alternatives directly with `ruby_ir_pattern`.

```json
{"left":"Spectrometer#bands","right":"Spectrometer#coordinates","realize":true}
```

Plain patterns describe shared structure. With `realize: true`, match the strategy in `data.variants` or `omitted.variants`. For missing detail, repeat with `pointer` set to `/variants/N/verification` using its zero-based position. Check lifetimes and event order before cost.

## CLI alternatives

```sh
ruby-ir effects 'Mixer#dispense' | jq '.data | {status, groups: [.definitions[].effects.stability_groups]}'
ruby-ir realize 'Spectrometer#bands' 'Spectrometer#coordinates' | jq '.data | {status,reason,variants:[.variants[]? | {strategy,status,behavior}]}'
```

Preserve a separate baseline for CLI `compare` across revisions. Keep snapshots private and treat generated patches as suggestions. Report bounded results with their limits. For requested edits, run affected tests and refresh before querying the changed code.
