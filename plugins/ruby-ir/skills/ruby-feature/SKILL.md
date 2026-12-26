---
name: ruby-feature
description: Plan or implement new behavior in existing Ruby code. Use ruby-ir to locate entry points, reuse existing logic and preserve caller contracts.
---

# Extend existing behavior

Identify which existing behavior must survive the change. Query only what could affect the implementation or its tests.

Use MCP or the CLI at the Ruby root. Reuse a current snapshot. If unsure, refresh with `ruby_ir_index {}` or `ruby-ir index .`. Stats cannot detect edits. If `skipped` is nonzero, check `ruby_ir_stats {"diagnostics":true}` or `ruby-ir diagnostics` before inferring absence.

## Choose the relevant evidence

- **Propagating a new option?** Use `ruby_ir_sites {"name":"capture"}` with the actual selector. Check the receiver, keyword forwarding and defaults at each relevant site. A name match alone cannot resolve dispatch.
- **Reusing a result?** Use `ruby_ir_analyze` with `symbol` and `analysis` set to `provenance` for value origins or `effects` for repeated reads and writes. Check empty results, ordering and side effects that matter for this feature.
- **Unclear ownership?** Use `responsibilities` on the existing entry point to locate where the needed state is already available.

The CLI can return just the caller locations and receivers.

```sh
ruby-ir sites capture | jq -c '.data.sites[] | {in,receiver,path,line}'
```

Narrow omitted results with an MCP `pointer` relative to `data`. Keep source private. For plans, explain the integration point and tradeoff. For edits, test the new behavior and an unchanged caller. Refresh before querying changed code.
