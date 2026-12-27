# Expression IR

The current format is version 4. It adds a digest of each definition and the names that occur outside method records. An index with an older format is parsed again on the next `ruby-ir index`.

A line number can identify a reference without explaining what it reads. In the [walkthrough](walkthrough.md), a reference to `stock` inside a block reads a method local, while `pump` is a new parameter on each invocation. The expression arena preserves this distinction so every analysis can use the same identities.

## From a directory to a snapshot

```mermaid
flowchart LR
  Files[UTF-8 Ruby files] --> Manifest[Sorted paths and hashes]
  Manifest --> Worker[Prism worker]
  Worker --> Validate[Validate spans and IDs]
  Validate --> Store[(SQLite)]
  Store --> View[Read snapshot]
  View --> Pass[Analysis]
  Pass --> JSON
```

1. [The engine](../crates/engine/src/lib.rs) canonicalizes the source root and inventories `.rb` and `.rake` files below `app/` and `lib/`. Paths in the manifest are relative to the root. Batches are keyed by file content.
2. [The frontend](../crates/prism/src/lib.rs) starts a single worker for an indexing run. The initial handshake reports the protocol, Ruby and Prism versions. The frontend fingerprint also includes the embedded worker source. Requests and responses use newline-delimited JSON.
3. [The store](../crates/store/src/lib.rs) begins an update. A database belongs to one root. Removed paths lose their old methods and calls. Unchanged files can be reused when the frontend and IR are compatible.
4. Before parsing a changed file, the engine checks its bytes against the manifest. It lowers the file, validates the result and replaces that file's records inside the transaction.
5. A second manifest must match the first before commit. A detected concurrent edit or a failed worker aborts the batch. A file with a syntax error or another encoding than UTF-8 stays in the snapshot without definitions. `index` counts it in `skipped`, and `diagnostics` gives the reason. Readers can still use the preceding committed snapshot.

The snapshot digest covers the IR version, frontend fingerprint and ordered manifest. To compare two source revisions, keep separate databases. The [schema](../crates/store/src/schema.sql) separates store metadata, source file diagnostics, serialized methods, call-site rows and names outside methods. Query-time analyses can evolve independently of the stored arenas.

## Definitions and dispatch

[The scanner](../crates/prism/src/worker.rb) visits static module and class bodies, method definitions, supported singleton scopes and inline visibility wrappers. The block in `Part = Data.define(:id) do` is the body of `Part`. This is the same for `Struct.new`, `Class.new` and `Module.new`. Top-level definitions belong to `Object`. An explicit `self` receiver or supported singleton scope identifies a singleton method. A definition passed to a send, such as `memoize def total`, is indexed with a diagnostic, because the send can replace the method. Dynamic receivers and definitions nested in unsupported DSL or conditional contexts produce file diagnostics. Check `diagnostics` before interpreting an absence.

`explain` returns available definitions and call syntax. A bare send has a different lookup context from a send to an arbitrary expression. Matching selectors alone cannot resolve inheritance, callbacks, runtime class reopening or dynamic dispatch. `sites` is a selector inventory. It includes sends in class bodies and task blocks, where `in` is the class or `Object`. Keep every candidate if lookup is ambiguous.

## One arena per method

[Lowering](../crates/prism/src/lower.rb) builds indexed vectors. A reference is meaningful only within its definition and snapshot.

| Reference | Target | Meaning |
|---|---|---|
| `ExprId` | `arena.exprs` | An operation, the lexical scope that contains it and a span |
| `ScopeId` | `arena.scopes` | Method, block or lambda, with an ordered body and a parent |
| `BindingId` | `arena.bindings` | A variable declared in a particular scope |
| `site` | `sites` | Selector, receiver preview, safe navigation and location |

Source spans use zero-based UTF-8 byte offsets with an exclusive end and a one-based source line. Slice the original bytes. Character positions can disagree with byte offsets as soon as a comment contains a multibyte character.

Child expressions are lowered before the parent. Expression edges point backwards in the arena. Site numbering follows its own allocation order. Neither vector is an execution trace. A block points to a child scope and entering its body requires a separate control-flow edge.

| Operation | Information retained |
|---|---|
| `read`, `write`, `target` | Binding, lexical depth and assignment details where applicable |
| `ivar_read`, `ivar_write` | Instance variable name, assignment operator and right-hand side where applicable |
| `call` | Site, optional receiver, ordered arguments, optional block and setter syntax |
| `branch`, `and`, `or` | Predicate and alternatives or short-circuit operands |
| `block`, `yield`, `jump` | Scope transition, actual arguments, or an exit such as `next` |
| `group`, `literal` | Prism form and children or original token. A group `token` holds what the children omit: range operator and open ends, constant name, regex flags or heredoc tag |
| `opaque` | Unsupported Prism form and any children the frontend could retain |

## Lexical resolution

Each scope records its local names and parameter roles. A local reference uses Prism's depth to walk the parent chain, then resolves the name in the declaring scope. A nested block can shadow a method local or capture it. A depth greater than zero describes a capture. A send with no explicit receiver is still a call. The text of the name alone cannot decide between those cases.

Optional parameters can reference default expressions. Scope metadata also preserves parameter source for checks that must distinguish call conventions. [Arena validation](../crates/core/src/arena.rs) checks references and lexical relationships before a method is accepted. Unsupported body operations can leave a usable call inventory while a more demanding pass reports a limitation.

## From the arena to an answer

Run these commands after [creating the sample](walkthrough.md).

```sh
"$BIN" --db "$DB" ir "$M" | jq '.data.definitions[0].arena.scopes'
"$BIN" --db "$DB" bindings "$M" | jq '.data.definitions[0]'
"$BIN" --db "$DB" sites demand | jq '.data.sites'
```

[Local flow](../crates/analysis/src/flow.rs) attaches path guards to steps and possible writes to reads. Alternative paths form a disjunction. Conditions within a path must hold together. An early return removes its path from normal continuation. An entry value can still reach a read if some path has no intervening write. The analysis limits path count to 64 and nesting depth to 128. A budget or unsupported operation yields a limitation. For a loop or a captured local, use [block flow](block-flow.md) to distinguish entry, repetition and resumption.
