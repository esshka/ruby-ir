# Walkthrough with a small Ruby project

This exercise follows two questions from an initial source span to a reviewable change. Can we isolate a calculation without changing how often an object is queried? Can two queries share a scanner without extending a value's lifetime?

## Create an isolated project

Run the shell blocks from the repository root in the same shell. The directory is disposable. Each database belongs to one source root. The Ruby files are inputs to the parser and do not need to define the external services they call.

```sh
cargo build --release --locked
BIN="$PWD/target/release/ruby-ir"
LAB=$(mktemp -d)
SRC="$LAB/source"
DB="$LAB/original.sqlite3"
mkdir -p "$SRC/app/models"
cat > "$SRC/app/models/mixer.rb" <<'RUBY'
class Mixer
  def dispense(pumps)
    stock = capacity
    pumps.each do |pump|
      next if pump.demand <= 0
      break if stock == 0
      if stock >= pump.demand
        dose = pump.demand
      else
        dose = stock
      end
      log(pump: pump, dose: dose)
      stock -= dose
    end
  end
end
RUBY
cat > "$SRC/app/models/spectrometer.rb" <<'RUBY'
class Spectrometer
  def bands(device, channel = 2, mode = :raw)
    readings = []
    cursor = 0
    stream = capture(device, mode)
    stream.each do |sweep|
      cursor += 1
      next if cursor < channel
      if cursor == channel
        sweep.each { |level| readings << level }
        break
      end
    end
    readings
  end

  def coordinates(device, channel = 2, mode = :raw)
    points = [[0, 0]]
    position = 0
    scans = capture(device, mode)
    scans.each do |scan|
      position += 1
      next if position < channel
      if position == channel
        scan.each_with_index { |sample, axis| points << [sample, axis] }
        break
      end
    end
    points
  end
end
RUBY
M='Mixer#dispense'
L='Spectrometer#bands'
R='Spectrometer#coordinates'
"$BIN" --db "$DB" index "$SRC"
"$BIN" --db "$DB" index "$SRC"
```

The first scan should parse two files. The second should reuse both and return the same snapshot. Keep the variables for the other guides. They use `jq` to narrow the JSON to the facts under discussion.

## Trace one dose

```sh
"$BIN" --db "$DB" bindings "$M" | jq '.data.definitions[0]'
"$BIN" --db "$DB" block-flow "$M" | jq '.data.definitions[0].block_flow'
"$BIN" --db "$DB" provenance "$M" --iterations 2 | jq '.data.definitions[0].provenance'
```

Follow `stock` from the initial call through the update. The block parameter `pump` belongs to the activation. The enclosing method owns `stock`. A skipped pump leaves stock unchanged. A completed dose is both recorded and subtracted. A new helper must preserve the agreement between those two uses.

Consider stock 7 and stable demands 0, 3 and 6. The first skips. The second records 3 and leaves 4. The third records 4 and leaves 0. Now suppose the next three observations on a single pump are 2, 2 and 9. The guard passes, the comparison chooses the demand arm, and the last observation produces a dose of 9. With stock 7 the next state is −2. The arithmetic depends on a getter contract.

## Trace one sweep

```sh
"$BIN" --db "$DB" pattern "$L" "$R" | jq '.data.pattern | {root, metrics, links, replay}'
"$BIN" --db "$DB" realize "$L" "$R" > "$LAB/variants.json"
jq '.data.variants[] | {strategy, status, behavior}' "$LAB/variants.json"
```

Both methods select one sweep by position. The first collects levels. The second starts with a reference point and adds a pair for each sample. If channel 2 does not exist, the results differ by construction. Compare each rewritten entry with its own original. Equivalence between the two entries was never a requirement.

Now inspect [the lifetime counterexample](row-equivalence.md). When a device recycles a sweep on return from its callback, retaining the sweep and reading it later can change the outcome even if the selection predicates are identical.

## Extend an existing capability

Use the [feature development guide](feature-development.md) to add a peak query. The result of `bands` already contains the required values. The extra reference point in `coordinates` would change the answer for negative readings.

## Try a second edit

In a separate copy of the source directory, reverse the two elements inside the coordinate pair. Index that copy under a new database. A change to the projection can leave loop structure and member names intact. Check which parts of the [pattern](abstraction-pattern.md) remain common and which [realization constraints](pattern-realization.md) reject the edit. This is a useful distinction between describing a pair and proposing an implementation.
