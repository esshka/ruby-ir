# Control flow through Ruby blocks

A lexical parent identifies the owner of a slot. It does not identify the assignment that supplied the current value. The [block-flow pass](../crates/analysis/src/block_flow/mod.rs) first builds a control-flow graph, then propagates possible definitions to a fixed point.

## Inspect a captured variable

Use the variables from the [walkthrough](walkthrough.md).

```sh
"$BIN" --db "$DB" block-flow "$M" |
  jq '.data.definitions[0].block_flow |
      {status, loops, stock_reads:[.reads[] | select(.name == "stock")]}'
```

The method can enter the iterator with its initial stock, revisit it after dispensing a dose or skip an activation without changing stock. Flattening the method into a list of assignments would lose these alternatives.

## Control graph

[Construction](../crates/analysis/src/block_flow/cfg.rs) respects evaluation order. The receiver and arguments precede a call. A compound assignment reads its existing binding and evaluates its right-hand side before the write. Logical assignment can bypass the write. A branch evaluates its predicate before choosing a truthy or falsy edge. Short-circuit operators preserve the bypass path.

```mermaid
flowchart TD
  Call -->|empty| Resume
  Call -->|first| Entry
  Entry --> Body
  Body -->|next or fallthrough| Latch
  Latch -->|repeat| Entry
  Latch -->|exhausted| Resume
  Body -->|break| Resume
  Body -->|return| Exit
```

A literal block has four anchors. The call may yield for the first time or skip the body. The block entry binds parameters. The latch may repeat or return normally. The resume point continues evaluation in the enclosing scope.

Each nested iterator installs its own targets for `next` and `break`. Exiting an ordinary synchronous block with `return` can leave the enclosing method. Jump arguments are evaluated before the exit. Structural reachability starts at method entry. An unreachable write does not supply a definition even when its node remains in the graph.

## Reaching definitions

[Propagation](../crates/analysis/src/block_flow/reaching.rs) maintains a set of possible origins per binding. For a node n and a binding b, the transfer rule is equivalent to the following set operations.

```text
IN[n,b]  = union of OUT[p,b] for reachable predecessors p
OUT[n,b] = {definition at n}     when n assigns b
           IN[n,b]               otherwise
```

Entering a block restores the correct lifetime of its locals and parameters. Captured bindings continue across activations. Repetition evidence distinguishes an origin that has crossed a repeat edge. A read with several sources describes alternatives. It gives neither a probability nor a total ordering.

The worklist revisits successors when input facts grow. The set of definitions and repeat markers is finite, and each transfer is monotone. A loop can therefore be summarized without executing a fixed number of iterations.

## Reading the result

Inspect `nodes` and `edges` to reconstruct the path. Use `loops` to map scope IDs to anchors and `reads[].sources` to follow writes. An entry parameter may have no expression for its definition. Keep the node and repeat evidence when the same assignment can reach a later activation.

For the mixer, the first stock test can see only the initialization. After a completed activation the update can reach the next test. After a skipped activation the preceding value remains available. A break reaches the continuation directly. Use [provenance](provenance.md) to ask how much the stock changed.

The graph models synchronous activation for recognized selectors including `each`, `each_with_index`, `each_with_object`, `find_each`, `map`, `filter_map`, `flat_map`, `select`, `reject` and `times`. It does not simulate the collection built by every selector. Safe navigation bypasses the arguments and send on the nil path. It makes no general guarantee about callbacks stored for later invocation, concurrent execution or the number of times a dynamic receiver yields. A syntactically possible path can also have contradictory predicates. Use the verification pass for supported numeric reachability questions.
