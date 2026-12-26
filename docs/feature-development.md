# Building a feature on an existing Ruby codebase

Suppose a spectrometer already exposes two ways to read a channel. A new requirement asks for its highest measured level. Before designing another scanner, find the existing entry points, establish what their callers observe and decide where the new behavior belongs.

This guide uses the synthetic [walkthrough](walkthrough.md). Run its shell blocks first. All edits below happen in a temporary copy.

## 1. Translate the requirement into observable behavior

For this exercise, a device yields finite sweeps of comparable numbers. Add `Spectrometer#peak` with the same channel and mode defaults as `bands`. A missing channel or an empty sweep returns `nil`. Negative levels are valid. Read the device only once per request and stop at the selected sweep. Keep both existing public queries unchanged.

Separate the source of each constraint. The channel convention and stop behavior already exist in code. Returning `nil` for an absent peak is a new product decision. Comparability is an input assumption. Recording these separately prevents the agent from reporting a proposed rule as a discovered fact.

## 2. Locate the integration point

```sh
"$BIN" --db "$DB" sites capture | jq '.data.sites'
"$BIN" --db "$DB" sites bands | jq '.data.sites'
"$BIN" --db "$DB" explain "$L" | jq '.data.definitions'
"$BIN" --db "$DB" responsibilities "$L" |
  jq '.data.definitions[0].responsibilities | {units,edges}'
"$BIN" --db "$DB" pattern "$L" "$R" | jq '.data.pattern | {variables,links}'
```

The two `capture` sites point to existing device readers. Inspect the receiver and arguments before treating a site as a caller. A selector match can include unrelated methods and miss dynamic calls. In a larger application, inspect callers of both public queries and the tests for device adapters as well.

Read the projection terms in the pattern. `bands` returns levels. `coordinates` attaches the axis and inserts a reference point. Computing a maximum over the latter can introduce a spurious zero when all measured values are negative. That small difference determines which existing method is a suitable dependency.

## 3. Compare two ways to extend the code

| Approach | Existing behavior reused | Cost or obligation |
|---|---|---|
| Call `bands` and take the maximum | Channel selection, early exit, loading and empty-array behavior | Materializes one array of levels |
| Extract a synchronous visitor and update a running maximum | Channel selection shared by three queries | Changes existing methods, requires regression checks and a clear lifetime contract |

For ordinary finite sweeps, the direct call is a smaller change. If the requirement later includes bounded memory, inspect the [visitor variant](pattern-realization.md) and compute the maximum while the sweep is live. Avoid a helper that stores a borrowed sweep for later consumption. The [row model](row-equivalence.md) gives a counterexample.

## 4. Add the entry point in a separate snapshot

This example reopens the class in a second file to keep the original source byte-for-byte intact. An application may instead keep related methods in a single class file.

```sh
FEATURE="$LAB/feature"
cp -R "$SRC" "$FEATURE"
cat > "$FEATURE/app/models/peak.rb" <<'RUBY'
class Spectrometer
  def peak(device, channel = 2, mode = :raw)
    bands(device, channel, mode).max
  end
end
RUBY
"$BIN" --db "$LAB/feature.sqlite3" index "$FEATURE"
"$BIN" --db "$LAB/feature.sqlite3" explain 'Spectrometer#peak' |
  jq '.data.definitions[0].calls'
"$BIN" --db "$LAB/feature.sqlite3" sites bands | jq '.data.sites'
```

The new method adds a send to `bands` and one to `max`. Verify the receiver and arguments. A successful lookup does not establish that a production autoloader will load the new file. Account for project conventions when placing a real implementation.

## 5. Check the new contract

The following Ruby test loads only the synthetic classes created above. It uses a stream that raises if the scanner requests a sweep after the selected second one.

```sh
ruby -I "$FEATURE/app/models" -rspectrometer -rpeak <<'RUBY'
reader = Spectrometer.new
opens = []
reader.define_singleton_method(:capture) do |device, mode|
  opens << mode
  device
end
stream = Enumerator.new do |out|
  out << [100]
  out << [-9, -4, -6]
  raise "read past the selected channel"
end
raise unless reader.peak(stream) == -4
raise unless reader.peak([[5, 8]], 1, :scaled) == 8
raise unless reader.peak([[1], []]).nil?
raise unless reader.peak([]).nil?
raise unless opens == [:raw, :scaled, :raw, :raw]
raise unless reader.bands([[5]], 1) == [5]
raise unless reader.coordinates([[5]], 1) == [[0, 0], [5, 0]]
RUBY
```

The new entry has no original implementation to compare against. Use acceptance tests for its specified behavior. For changes to existing paths, keep regression tests and use the supported equivalence checks where their assumptions fit.

## A compact context for an agent

Supply the requirement, new acceptance cases, snapshot, relevant definitions, caller evidence, data and control dependencies, external effects, potential owners and unresolved assumptions. Include the reason for rejecting a tempting reuse candidate. In this example the synthetic reference point explains more about the risk than an entire source tree would.

On a real feature, repeat those steps from the user-facing entry point through the state change and its observers. Look for persistence, callbacks, notifications and retries. Match each intended change to a test and keep an explicit list of existing behaviors that must remain stable.
