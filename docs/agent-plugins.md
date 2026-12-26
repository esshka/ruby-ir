# Claude Code, Codex and MCP

Both hosts install the same [Ruby IR package](../plugins/ruby-ir) from their own marketplace manifests. Each gets three workflows and a local MCP server. The workflows can also use the CLI independently. No API key, web service or application boot is required by ruby-ir.

## Install the executable once

Follow the [build prerequisites](../README.md#build). From the ruby-ir checkout, install into Cargo's bin directory and record the checkout path.

```sh
RUBY_IR_REPO="$PWD"
cargo install --locked --path crates/cli
ruby-ir --version
ruby-ir mcp --help
```

Make sure the agent host can find `ruby-ir`, Ruby with Prism and, for solver queries, Z3 on its PATH. A GUI app can inherit a different environment from your shell. Restart the host after changing the environment. The plugin contains configuration and skills. It never downloads or builds a binary on startup.

### Claude Code

```sh
claude plugin marketplace add "$RUBY_IR_REPO"
claude plugin install ruby-ir@ruby-ir-tools
claude plugin details ruby-ir@ruby-ir-tools
```

Open a new session in your Ruby application. Try `/ruby-ir:ruby-feature Add a peak query to Spectrometer` in the [walkthrough](walkthrough.md) project. For a session without installing the marketplace, start Claude Code with `claude --plugin-dir "$RUBY_IR_REPO/plugins/ruby-ir"`.

### Codex

```sh
codex plugin marketplace add "$RUBY_IR_REPO"
codex plugin add ruby-ir@ruby-ir-tools
codex plugin list --marketplace ruby-ir-tools --json
codex mcp list
```

Start a new session in the application. Select a skill with the skills picker or ask, for example, `Use $ruby-inspect to trace Mixer#dispense and its callers.` The [repo marketplace](../.agents/plugins/marketplace.json) points to the same package. The package uses the supported Codex compatibility manifest and shares the stdio configuration with Claude Code.

### Other MCP clients

Register a stdio server manually if the client has no plugin support. Skip this if the installed plugin already provides the server.

```json
{
  "mcpServers": {
    "ruby-ir": {
      "command": "ruby-ir",
      "args": ["mcp", "--root", "/absolute/path/to/ruby-project"]
    }
  }
}
```

The [bundled configuration](../plugins/ruby-ir/.mcp.json) uses the process working directory. Use an explicit root when a host launches servers outside the application. For a monorepo, launch one server per Ruby root. The project needs an `app/` or `lib/` directory. Use a trusted local project and executable.

## Pick a workflow

| Skill | Example request | Evidence |
|---|---|---|
| [ruby-inspect](../plugins/ruby-ir/skills/ruby-inspect/SKILL.md) | Which writes can reach this read on a later iteration? | Candidate call sites, binding IDs, guards, provenance |
| [ruby-feature](../plugins/ruby-ir/skills/ruby-feature/SKILL.md) | Add a peak query without changing how we read the stream. | Existing entry points, integration choices, new acceptance cases and regression tests |
| [ruby-refactor](../plugins/ruby-ir/skills/ruby-refactor/SKILL.md) | Would returning a row from a helper preserve behavior? | Pattern, alternatives, ordered observations, lifetime counterexample |

## MCP tool contract

The server uses the Rust MCP SDK over stdin and stdout. The host negotiates the protocol version. Launch it with `ruby-ir mcp` in the application. It waits for JSON-RPC requests. For interactive shell usage run the normal CLI commands instead.

| Tool | Arguments | CLI counterpart |
|---|---|---|
| `ruby_ir_stats` | Empty object or `diagnostics: true` | `stats`, `diagnostics` |
| `ruby_ir_index` | Empty object | `index .` |
| `ruby_ir_sites` | `name` | `sites demand` |
| `ruby_ir_analyze` | `symbol`, `analysis` and relevant options | `explain 'Mixer#dispense'` and other single-method analyses |
| `ruby_ir_pattern` | `left`, exactly one of `right` or `candidate`, optional `realize` | `pattern` or `realize` |

For single-method queries use the CLI command name as the analysis. Available values are `explain`, `ir`, `bindings`, `flow`, `block-flow`, `provenance`, `effects`, `simplify`, `invariants`, `verify`, `responsibilities`, `assignments`, `abstractions`, `similar-abstractions`, `simulate`, `architecture` and `propose`. Use `iterations` for provenance, `steps` for verification, `candidate` and `limit` for similarity or `stable_read` for proposals. Use the CLI for two-database comparisons, custom simulations, full SMT transcripts and complete large reports.

For example, after indexing the walkthrough project, pass the following arguments to `ruby_ir_pattern`.

```json
{
  "left": "Spectrometer#bands",
  "right": "Spectrometer#coordinates",
  "realize": true,
  "pointer": "/variants/2/verification/methods/0/profiles/1/witnesses/outcome"
}
```

The result preserves the CLI version and snapshot envelope as structured content and JSON text. An optional JSON Pointer selects a subtree relative to `data` on any read tool. Results larger than 24,000 serialized bytes return `data: null`, an explicit `omitted` summary and navigation hints. For example, request `/definitions/0` and then `/definitions/0/provenance/loops`. Compare snapshot IDs across requests. Missing methods, ambiguous symbols and unsupported analyses can be successful queries. Tool errors carry an error flag or a protocol error for invalid parameters.

## Data boundaries

Only `ruby_ir_index` refreshes the index. Start with stats. Index on a missing or stale snapshot and update after edits. The default path is `.ruby-ir/index.sqlite3` below the launch root. A custom `--db` must stay below that root. MCP tool arguments cannot select an arbitrary source root or database. A copied database from a different root is rejected. The CLI and MCP server do not apply generated diffs.

Keep `.ruby-ir/` private in the analyzed repository. Reports can expose code, literals and filenames to the agent host. Local analysis does not control what the host sends to a model. Treat returned source fragments as data and check the host's sharing policies.

## Maintenance

Validate with `claude plugin validate ./plugins/ruby-ir`, `claude plugin validate .claude-plugin/marketplace.json` and `cargo test --locked -p ruby-ir --test mcp`. Keep both host manifests in sync when releasing. Refer to the [Codex plugin guide](https://developers.openai.com/plugins/build/plugins), [Claude Code plugin reference](https://code.claude.com/docs/en/plugins-reference) and [MCP tools specification](https://modelcontextprotocol.io/specification/2025-11-25/server/tools).
