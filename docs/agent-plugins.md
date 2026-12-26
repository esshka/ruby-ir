# Claude Code, Codex and MCP

Both hosts install the same [Ruby IR package](../plugins/ruby-ir) from their own marketplace manifests. Each gets three workflows and a local MCP server. The workflows can also use the CLI independently. No API key, web service or application boot is required by ruby-ir.

## Install the executable once

Check the [prerequisites](../README.md#1-install-the-cli). Install [ruby-ir-cli](https://crates.io/crates/ruby-ir-cli) from crates.io. Both hosts share the same executable.

```sh
cargo install --locked ruby-ir-cli
ruby-ir --version
ruby-ir mcp --help
```

To use the latest GitHub revision instead, run `cargo install --locked --git https://github.com/esshka/ruby-ir.git ruby-ir-cli`. The marketplace commands below work with either installation.

Check Prism with `ruby -rprism -e 'puts Prism::VERSION'`. If the gem is missing, run `gem install prism` for the Ruby version used by your project. For `verify`, `compare` and `propose`, check `z3 --version`.

Make sure Cargo's bin directory (usually `~/.cargo/bin`) is on the agent's PATH. The agent host needs `ruby-ir`, Ruby with Prism and, for solver queries, Z3 on its PATH. A GUI app can inherit a different environment from your shell. Restart the host after changing the environment. The plugin contains configuration and skills. It never downloads or builds a binary on startup.

Run `ruby-ir index .` and `ruby-ir stats` from your Ruby application root. Check the file and method counts. Keep `.ruby-ir/` in that application's ignore rules.

### Claude Code

```sh
claude plugin marketplace add https://github.com/esshka/ruby-ir.git
claude plugin install ruby-ir@ruby-ir-tools
claude plugin details ruby-ir@ruby-ir-tools
```

Check for three skills and one MCP server. Open a new session in your Ruby application. Try `/ruby-ir:ruby-feature Add a peak query to Spectrometer` in the [walkthrough](walkthrough.md) project. Run `claude mcp list` in a trusted application directory to check the server. Claude Code can skip health checks in an untrusted directory.

### Codex

```sh
codex plugin marketplace add https://github.com/esshka/ruby-ir.git
codex plugin add ruby-ir@ruby-ir-tools
codex plugin list --marketplace ruby-ir-tools --json
codex mcp list
```

Check for `"enabled": true` and an MCP entry for `ruby-ir`. Start a new session in the application. Select a skill with the skills picker or ask, for example, `Use $ruby-inspect to trace Mixer#dispense and its callers.` The [repo marketplace](../.agents/plugins/marketplace.json) points to the same package. The package uses the supported Codex compatibility manifest and shares the stdio configuration with Claude Code.

### Local plugin development

For an unpublished checkout, follow the [source build guide](../README.md#build).
From the checkout root, install the local CLI with `cargo install --locked --path crates/cli`.
Use the absolute path of the checkout instead of the HTTPS URL in the marketplace
commands above. Both sources have the same marketplace name, so use a separate
test profile if you already installed the public version. For a single Claude
Code session, launch `claude --plugin-dir /absolute/path/to/ruby-ir/plugins/ruby-ir`
from the application.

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

Validate with `claude plugin validate ./plugins/ruby-ir`, `claude plugin validate .claude-plugin/marketplace.json` and `cargo test --locked -p ruby-ir-cli --test mcp`. Keep both host manifests in sync when releasing. Refer to the [Codex plugin guide](https://developers.openai.com/plugins/build/plugins), [Claude Code plugin reference](https://code.claude.com/docs/en/plugins-reference) and [MCP tools specification](https://modelcontextprotocol.io/specification/2025-11-25/server/tools).
