# <img src="site/mark.svg" width="32" alt=""> ruby-ir

**Give your AI agent a way to check its assumptions about Ruby code.**
Find where a feature belongs, trace values through blocks and see which
refactorings change behavior. Works with Claude Code, Codex and the CLI.

[crates.io](https://crates.io/crates/ruby-ir-cli) · [Interactive example](https://esshka.github.io/ruby-ir/#demo) · [Quick start](#quick-start) · [Agent setup](docs/agent-plugins.md) · [Guides](#guides)

## Why pair an AI agent with ruby-ir?

> Can I extract a helper that returns a row and read it after the block?

An agent can spot the duplicated loop and suggest a helper. A test with a
nonempty array passes. But what if the stream releases the row as soon as
the block ends?

```ruby
# Read inside the block
stream.each do |row|
  read(row)
  break
end

# Proposed extraction
row = first_row(stream)
read(row)
```

In the [sample project](docs/walkthrough.md), `ruby-ir realize` generates five
ways to share the loop. It checks each one against the original in **308 cases**
across two methods and two rules for how long a row stays valid.

| What happens to the row? | Read inside the block | Return it, then read |
| --- | --- | --- |
| It stays valid | Same values | Same values, different event order |
| It expires on block exit | Read succeeds | **`expired_row`** |

**The decision changes.** Have the helper yield the row while it is still
valid. The agent can find this risk on its own, but would need to design
the lifetime test and compare the traces. Here it gets a repeatable check,
the failing input and the exact event that moved. The result is bounded
by the [modeled cases](docs/row-equivalence.md), so application tests still matter.

[Try both lifetime rules →](https://esshka.github.io/ruby-ir/#demo)

## How it works

| Step | What happens |
| --- | --- |
| **Index** | Prism parses Ruby files into a local SQLite snapshot without booting your app. |
| **Trace** | Rust follows values through methods and blocks. The CLI returns JSON, and the plugins request the same evidence over MCP. |
| **Decide** | You and your agent review source locations, assumptions and counterexamples before changing code. |

## Quick start

### 1. Install the CLI

Run this from any directory with a current Rust toolchain, a C compiler, SQLite
development files and Ruby with Prism. Only solver-backed checks require Z3.
The [package](https://crates.io/crates/ruby-ir-cli) is `ruby-ir-cli`. The command is `ruby-ir`.

```sh
cargo install --locked ruby-ir-cli
ruby-ir --version
```

<details>
<summary>Install the latest GitHub revision instead</summary>

```sh
cargo install --locked --git https://github.com/esshka/ruby-ir.git ruby-ir-cli
ruby-ir --version
```

</details>

### 2. Index your Ruby project

Run these commands in the application root containing `app/` or `lib/`.
Check the file and method counts. Repeat `index` after edits to refresh changed files.

```sh
ruby-ir index .
ruby-ir stats
```

Keep `.ruby-ir/` out of version control. The index and reports can contain source code.

### 3. Connect your agent

Pick your client. Both plugins start the MCP server included in the CLI.
If you prefer the terminal, skip to step 4.

**Claude Code**

```sh
claude plugin marketplace add https://github.com/esshka/ruby-ir.git
claude plugin install ruby-ir@ruby-ir-tools
claude plugin details ruby-ir@ruby-ir-tools
```

**Codex**

```sh
codex plugin marketplace add https://github.com/esshka/ruby-ir.git
codex plugin add ruby-ir@ruby-ir-tools
codex plugin list --marketplace ruby-ir-tools --json
```

### 4. Ask your first question

Start a new session in the application. Replace `Spectrometer` with a class
from your project or use the [sample project](docs/walkthrough.md).

| Client | Try this |
| --- | --- |
| Claude Code | `/ruby-ir:ruby-feature Where can I add peak detection to Spectrometer without reading the stream twice?` |
| Codex | `Use $ruby-ir:ruby-feature to find where to add peak detection to Spectrometer without reading the stream twice.` |
| Terminal | `ruby-ir explain 'Spectrometer#bands'` |

In the sample, `ruby-ir pattern` shows that `coordinates` inserts a zero
while `bands` starts empty. For readings `[-9, -4, -6]`, the extra zero
would hide the real peak, `-4`. The agent can reuse `bands(...).max` and
add that exact regression test. [See the implementation and tests →](docs/feature-development.md)

## Guides

[Inspect a method](docs/walkthrough.md) · [Add a feature](docs/feature-development.md) · [Check a refactoring](docs/behavioral-equivalence.md) · [Review a branch](docs/review.md) · [Troubleshoot plugins](docs/agent-plugins.md)

<details>
<summary>All analysis commands</summary>

| Question | Command and guide |
|---|---|
| Where is this name bound? | [`ir`, `bindings`, `explain` and `flow`](docs/expression-ir-v2.md) |
| Which assignments reach a block on a later iteration? | [`block-flow`](docs/block-flow.md) |
| How did a value change? | [`provenance`](docs/provenance.md) |
| Which reads, effects and laws need assumptions? | [`effects`, `simplify` and `invariants`](docs/invariants.md) |
| Is there an inductive proof or a reachable counterexample? | [`verify`](docs/invariant-verification.md) |
| What does this branch touch, and who calls it? | [`review`](docs/review.md) |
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

</details>

<details>
<summary>Read a JSON result</summary>

Use `Owner#method` for an instance method and `Owner.method` for a singleton method.
If you only know a selector, try `ruby-ir sites demand`. A matching name
identifies a possible caller. Verify dispatch in the source.

A successful command returns one JSON object with version fields, a snapshot ID
and a `data` payload. Check the status and limitations before using the result.
Missing or ambiguous definitions and unsupported analyses can be successful
queries. A bounded match leaves the general case open.

The default database is `.ruby-ir/index.sqlite3` in the working directory.
Use `--db PATH` consistently to separate projects or revisions. Patch generation
also checks the source on disk. The CLI never applies a generated diff.

</details>

## Build

To work on ruby-ir itself, clone the repository and build from the workspace
root. The included `.ruby-version` selects Ruby 3.4.9 for version managers.
The full test suite uses Z3. The [walkthrough](docs/walkthrough.md) uses
`jq` and creates a small Ruby project in a temporary directory. The optional
measurement scripts use Python 3.

```sh
git clone https://github.com/esshka/ruby-ir.git
cd ruby-ir
z3 --version
cargo build --release --locked
./target/release/ruby-ir --help
```

Use `RUBY_IR_RUBY` or `RUBY_IR_Z3` to select an executable explicitly. The
embedded Prism worker runs in a Ruby subprocess. Changing the Ruby executable
can change the index fingerprint.

## Workspace

| Crate | Responsibility |
|---|---|
| [ruby-ir-core](crates/core/src/lib.rs) | Versioned types, method arenas, validation and frontend protocol |
| [ruby-ir-prism](crates/prism/src/lib.rs) | Ruby worker, Prism lowering and subprocess transport |
| [ruby-ir-store](crates/store/src/lib.rs) | SQLite schema, atomic updates and read snapshots |
| [ruby-ir-analysis](crates/analysis/src/lib.rs) | Pure analyses, symbolic models, graph projections and rendering |
| [ruby-ir-engine](crates/engine/src/lib.rs) | Source discovery, queries, solver integration and patch checks |
| [ruby-ir-cli](crates/cli/src/main.rs) | Command-line interface, JSON output and stdio MCP server |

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
