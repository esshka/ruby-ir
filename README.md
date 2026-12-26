# ruby-ir

**ruby-ir** helps developers and AI agents build new features on existing Ruby codebases and refactor them safely. It indexes source locally and returns structured evidence about definitions, callers, state, control flow and effects. Use that evidence to decide what to reuse, where new behavior belongs and which existing contracts to preserve.

- **Adding a feature?** [Follow a new requirement from existing entry points to an implementation and acceptance tests](docs/feature-development.md). Find an integration point, compare reuse options and check the impact on existing callers.
- **Refactoring?** [Compare a helper extraction across snapshots](docs/behavioral-equivalence.md) or [generate implementations of a shared pattern](docs/pattern-realization.md). Review counterexamples and tradeoffs before editing.

The tool supplies facts, hypotheses and bounded checks. The developer or agent provides product requirements and makes the design decisions.

The CLI parses source with Prism without booting the application. Analysis runs in Rust. Some checks use a local Z3 process. Generated patches are suggestions and are never applied by the CLI.

## Claude Code and Codex

The [agent plugins](docs/agent-plugins.md) provide three skills for code inspection,
feature development and refactoring. Both use the same local CLI and MCP server.
Install the executable from this checkout with `cargo install --locked --path crates/cli`.
Then follow the [Claude Code](docs/agent-plugins.md#claude-code) or
[Codex](docs/agent-plugins.md#codex) setup. Other stdio clients can launch
`ruby-ir mcp --root /path/to/project`.

## Build

Use a Rust toolchain supporting edition 2024, a C toolchain, SQLite development files and Ruby with the Prism gem. The included `.ruby-version` selects Ruby 3.4.9 for version managers. Install Z3 for `verify`, `compare`, `propose` and the full test suite. The guides use `jq` for display. The optional measurement scripts use Python 3.

```sh
ruby -rprism -e 'p [RUBY_VERSION, Prism::VERSION]'
z3 --version
cargo build --release --locked
BIN="$PWD/target/release/ruby-ir"
"$BIN" --help
```

Use `RUBY_IR_RUBY` or `RUBY_IR_Z3` to select an executable explicitly. The Prism worker is embedded in the binary. It runs in a Ruby subprocess, so changing the Ruby executable can change the index fingerprint.

## Try it

Start with the [self-contained walkthrough](docs/walkthrough.md) to create two small Ruby classes in a temporary directory. To analyze your own source, run these commands from its root using the absolute binary path defined above. Replace the sample symbol with one from your code.

```sh
"$BIN" index .
"$BIN" stats
"$BIN" diagnostics
"$BIN" explain 'Mixer#dispense'
"$BIN" bindings 'Mixer#dispense'
"$BIN" block-flow 'Mixer#dispense'
```

The root needs an `app/` or `lib/` directory. Use `Owner#method` for an instance method and `Owner.method` for a singleton method. Quote symbols in the shell. If you know only a selector, try `"$BIN" sites demand`.

The default database is `.ruby-ir/index.sqlite3` relative to the working directory. Use `--db PATH` consistently to keep separate snapshots for different projects or revisions. Run `index` again after edits. Most queries read the last committed snapshot. Patch generation also requires matching files on disk.

**Keep source data local.** Indexes, query output, generated diffs and solver transcripts can contain application details. Choose a private database path or ignore the index directory in the analyzed repository. Check any output before sharing it. The ignore rules in this repository only apply inside this checkout.

## Reading a result

Each successful command writes one JSON object to standard output. Its envelope identifies the API, stored IR version, analysis version and snapshot. The command-specific payload lives under `data`. A nonzero exit and a diagnostic on standard error indicate a failed command. A successful query can still report a missing symbol, an ambiguous definition or an unsupported analysis.

1. Check the snapshot and the definition key. Reopened classes can have several definitions.
2. Read the status and limitations before processing values or costs.
3. Follow evidence back to the method, expression, source line and relevant assumptions.
4. Keep a conditional conclusion attached to its contract. A similarity score or a short bounded run does not establish general equivalence.

## Guides

| Question | Command and guide |
|---|---|
| Where is this name bound? | [`ir`, `bindings`, `explain` and `flow`](docs/expression-ir-v2.md) |
| Which assignments reach a block on a later iteration? | [`block-flow`](docs/block-flow.md) |
| How did a value change? | [`provenance`](docs/provenance.md) |
| Which reads, effects and laws need assumptions? | [`effects`, `simplify` and `invariants`](docs/invariants.md) |
| Is there an inductive proof or a reachable counterexample? | [`verify`](docs/invariant-verification.md) |
| Did extracting a helper change observable behavior? | [`compare`](docs/behavioral-equivalence.md) |
| Which extractions merit review? | [`architecture` and `propose`](docs/architecture-quality.md) |
| Which operations belong together? | [`responsibilities`](docs/responsibility-discovery.md) |
| Where could a responsibility live? | [`assignments`](docs/responsibility-assignment.md) |
| What crosses a proposed boundary? | [`simulate`](docs/architecture-simulation.md) |
| Which calculations, state and processes form related groups? | [`abstractions`](docs/abstraction-discovery.md) |
| Which other definitions have a similar structure? | [`similar-abstractions`](docs/abstraction-similarity.md) |
| Which parts are common, and which vary together? | [`pattern`](docs/abstraction-pattern.md) |
| How could the common behavior be implemented? | [`realize`](docs/pattern-realization.md) |
| Is an iterator value still valid when a helper returns? | [Bounded trace verification](docs/row-equivalence.md) |

The structural passes cover a broader set of methods than the verification and generation passes. The latter currently specialize in allocation loops and positional selection from an iterator. Read [the verification guide](docs/verification.md) for reproducible checks and model boundaries.

## Workspace

| Crate | Responsibility |
|---|---|
| [ir-core](crates/core/src/lib.rs) | Versioned types, method arenas, validation and frontend protocol |
| [ir-prism](crates/prism/src/lib.rs) | Ruby worker, Prism lowering and subprocess transport |
| [ir-store](crates/store/src/lib.rs) | SQLite schema, atomic updates and read snapshots |
| [ir-analysis](crates/analysis/src/lib.rs) | Pure analyses, symbolic models, graph projections and rendering |
| [ir-engine](crates/engine/src/lib.rs) | Source discovery, queries, solver integration and patch checks |
| [ruby-ir](crates/cli/src/main.rs) | Command-line interface, JSON output and stdio MCP server |

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

## Project website

Open [site/index.html](site/index.html) locally to preview the static landing page.
For GitHub Pages, select **GitHub Actions** as the source in the repository's Pages
settings. The [Pages workflow](.github/workflows/pages.yml) deploys on changes
to the site on `main` or a manual run. It builds links from the repository slug
and publishes only the landing page, CSS, JavaScript and two SVGs. No index,
source checkout or generated analysis reports are part of the artifact.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the development workflow, guidance on
writing reproducible examples, and the terms for contributions.

## License

You may use ruby-ir under either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option.
The SPDX expression is `MIT OR Apache-2.0`.

Running ruby-ir on a codebase does not change that codebase's license or
require you to publish its source.
