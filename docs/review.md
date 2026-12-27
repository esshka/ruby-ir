# Reviewing a branch

A diff shows the lines that changed. It does not show who calls the changed code, or which old code goes around a new callback. The `review` command collects both, so a reviewer or an agent knows what to read next.

## Try it

This example makes a small repository. A branch adds a callback that depends on `state`. An old importer writes `state` with `update_columns`, which runs no callbacks.

```sh
LAB=$(mktemp -d) && cd "$LAB" && git init -q -b main && mkdir app
cat > app/order.rb <<'RUBY'
class Order < ApplicationRecord
  def close(reason); update!(state: 'closed'); end
end
RUBY
cat > app/importer.rb <<'RUBY'
class Importer
  def run(order); order.update_columns(state: 'closed'); end
  def finish(order); order.close; end
end
RUBY
git add app && git -c user.name=me -c user.email=me@example.com commit -q -m base
cat > app/order.rb <<'RUBY'
class Order < ApplicationRecord
  after_update_commit :notify, if: :saved_change_to_state?
  def close(reason, by:); update!(state: 'closed'); end
  def notify; end
end
RUBY
ruby-ir review main > review.json
jq -c '.data.methods[] | {symbol,change,parameters,callers:[.callers[] | {in,via,in_diff}]}' review.json
jq -c '.data.callback_skips.elsewhere[] | {in,line,selector,matched}' review.json
```

```json
{"symbol":"Order#close","change":"changed","parameters":{"after":"reason, by:","before":"reason"},"callers":[{"in":"Importer#finish","via":null,"in_diff":null}]}
{"symbol":"Order#notify","change":"added","parameters":null,"callers":[{"in":"Order","via":"after_update_commit","in_diff":true}]}
{"in":"Importer#run","line":2,"selector":"update_columns","matched":["state"]}
```

There are two things to check. `Importer#finish` calls `close`, has no `in_diff` mark and does not pass the new keyword. `Importer#run` changes `state` and never notifies.

## Choose what to compare

| Command | Compares |
|---|---|
| `ruby-ir review main` | The working tree, with uncommitted and untracked files, against the commit where the branch left `main` |
| `ruby-ir review HEAD` | Only the uncommitted work |
| `ruby-ir review main --head topic` | A branch or commit that is not checked out |

The first two forms refresh the index of the project. Old revisions come from `git archive` and go to a temporary directory that is deleted at the end. The checkout, the branches and the Git index stay as they are. The command needs `git` and `tar`. Use `--root` if the Ruby project is in a subdirectory of the repository.

## Read the result

| Field in `data` | Content |
|---|---|
| `files` | Each file that differs, the number of changed methods and the index diagnostics. A changed file with `"methods": 0` changed only in its class body |
| `methods` | Definitions that were added, changed or removed, with their possible callers. `parameters` is present if the signature changed |
| `classes` | Other sends to the constant of a changed class, such as `Sync.perform_later` |
| `callback_skips.in_diff` | Writes that run no callbacks and no validations, in changed code |
| `callback_skips.watched` | Names that new callbacks, validations and change predicates such as `saved_change_to_state?` depend on |
| `callback_skips.elsewhere` | The same writes in unchanged methods, if they set a watched name. Best matches come first |

A definition that only moves, also to a different file, is not a change. A caller has these marks:

* `via` names the call that takes the method name as a symbol, for example `after_commit :sync` or `map(&:total)`.
* `in_diff` means that the caller is in changed code. Look first at the callers without it.
* `unresolved_receiver` means that the receiver can be an object of a different class.

Each list has at most 20 entries, and `omitted` counts the rest. If more than 20 callers with an unresolved receiver share a frequent name such as `call`, they are only counted. `other_constant_receivers` counts the sends that go to a different class.

## Limits

* Matching uses names. Inheritance, `include` and dynamic dispatch are not resolved. An empty caller list is not proof that a method is unused.
* Only `.rb` and `.rake` files below `app/` and `lib/` are read. Templates, `config/` and specs can hold more callers.
* `delete` and `insert` are not reported as writes, because most of their sends go to a Hash or an Array.
* `elsewhere_with_unknown_columns` counts the writes that take their columns from a variable, and the writes in class bodies and task blocks. They are not compared with `watched`.
* The command finds places to read. It does not judge the change. The [ruby-review](../plugins/ruby-ir/skills/ruby-review/SKILL.md) skill of the [plugin](agent-plugins.md) turns the report into a review. Its script [leads.sh](../plugins/ruby-ir/skills/ruby-review/leads.sh) also works without an agent. It prints a short list from this report and adds two things from Git: views that use a changed method, and old names that a refactoring left behind. Use [`compare`](behavioral-equivalence.md) to check a supported refactoring.

[The engine](../crates/engine/src/review.rs) builds the report. [The tests](../crates/cli/tests/review.rs) cover each field.
