# ruby-ir

Trace Ruby behavior before adding a feature or refactoring existing code.
The CLI parses Ruby with Prism, stores a local SQLite snapshot and exposes
structured analysis through JSON and a stdio MCP server.

[Quick start](https://github.com/esshka/ruby-ir#quick-start) ·
[Interactive example](https://esshka.github.io/ruby-ir/#demo) ·
[Claude Code and Codex](https://github.com/esshka/ruby-ir/blob/main/docs/agent-plugins.md)

## Install the CLI

Use a current stable Rust toolchain, a C compiler, SQLite development files
and Ruby with Prism. Solver-backed checks also require Z3.

```sh
cargo install --locked ruby-ir-cli
ruby-ir --version
```

From your Ruby project root, run `ruby-ir index .` and `ruby-ir stats`.
Inspect a method with `ruby-ir explain 'Owner#method'`. Keep `.ruby-ir/`
private and refresh the index after source changes.

## Workspace

| Package | Role |
| --- | --- |
| ruby-ir-cli | The `ruby-ir` executable and MCP server |
| ruby-ir-engine | Project indexing, query execution and solver integration |
| ruby-ir-analysis | Data flow, invariants, responsibilities and refactoring checks |
| ruby-ir-prism | Embedded Ruby worker for Prism parsing and lowering |
| ruby-ir-store | SQLite snapshots |
| ruby-ir-core | Expression IR, source spans and bindings |

The library packages evolve together. Use matching versions of all components.
See the [source repository](https://github.com/esshka/ruby-ir) for model
limitations and reproducible examples.

Licensed under MIT OR Apache-2.0.
