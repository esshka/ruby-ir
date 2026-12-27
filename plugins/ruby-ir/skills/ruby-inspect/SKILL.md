---
name: ruby-inspect
description: Explain existing Ruby behavior or assess change impact. Use ruby-ir to trace callers, variable bindings, block iterations, value origins and effects.
---

# Trace a Ruby question

Use MCP or the CLI at the Ruby root. Reuse a current snapshot. If unsure, refresh with `ruby_ir_index {}` or `ruby-ir index .`. Stats cannot detect edits. If `skipped` is nonzero, check `ruby_ir_stats {"diagnostics":true}` or `ruby-ir diagnostics` before inferring absence.

## Choose the shortest trace

- **Who might call it?** Use `ruby_ir_sites {"name":"demand"}` or `ruby-ir sites demand`. Check receiver and source location before inferring dispatch.
- **What does a branch or PR touch?** Run `ruby-ir review main`, or add `--head REV` for code that is not checked out. Read callers without `in_diff` first, then `callback_skips.elsewhere`. Templates and specs are not included.
- **Where is it defined?** Use `explain` for definitions and outgoing calls. Write `Owner#method` for instance methods and `Owner.method` for singleton methods.
- **Which value reaches a read?** Choose `bindings` for shadowing and captures, `flow` for local guards, `block-flow` across iterations or `provenance` for transformations.
- **Can repeated reads differ?** Use `effects`. Check stability assumptions before suggesting a cached value.

Call `ruby_ir_analyze` with the chosen `analysis` and `symbol`, or run `ruby-ir <analysis> 'Owner#method'`. Check the result's status and limitations. For a known unique definition, you can request just its loop updates.

```json
{"analysis":"provenance","symbol":"Mixer#dispense","pointer":"/definitions/0/provenance/loops"}
```

An MCP `pointer` selects within `data`. If `omitted` appears, narrow the selection. Combine results only from the same snapshot. Stop when the evidence answers the question. Cite the relevant path, method and line, flag unresolved dispatch and keep source fragments private.
