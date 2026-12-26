# frozen_string_literal: true

# Independent Ruby oracle for the bounded IR interpreter. Only run on trusted
# local code. Use actual yield/break/ensure and concrete input cell objects.
require 'digest'
require 'json'
require 'open3'
require 'tmpdir'

class RowProbe
  def initialize(events, number, width, fault, borrowed)
    @events, @number, @width, @fault, @borrowed = events, number, width, fault, borrowed
    @live = true
    @late = false
  end

  attr_reader :late

  def release
    @live = false
    @events << ['release', @number]
    raise IOError, 'release_error' if %w[release read_and_release].include?(@fault)
  end

  %i[each each_with_index].each do |selector|
    define_method(selector) do |&project|
      @events << [selector.to_s, @number]
      @late = true unless @live
      raise IOError, 'expired_row' if @late && @borrowed
      raise IOError, 'read_error' if %w[read read_and_release].include?(@fault)

      @width.times do |index|
        @events << ['cell', @number, index]
        cell = { 'cell' => [@number, index] }
        selector == :each ? project.call(cell) : project.call(cell, index)
        raise IOError, 'cell_error' if @fault == 'after_cell'
      end
      self
    end
  end
end

def observe(klass, method, profile, input)
  count, start, width, fault = input
  events = []
  rows = Array.new(count) { |i| RowProbe.new(events, i + 1, width, fault, profile == 'borrowed') }
  stream = Object.new
  stream.define_singleton_method(:each) do |&visit|
    rows.each_with_index do |row, i|
      events << ['enter', i + 1]
      visit.call(row)
    ensure
      row.release
    end
  end
  reader = klass.new
  reader.define_singleton_method(:capture) do |file, sep|
    events << ['load', file, sep]
    raise IOError, 'load_error' if fault == 'load'

    stream
  end
  outcome = begin
    result = reader.public_send(method, 'file', start, 'separator')
    ['return', result]
  rescue IOError => e
    ['raise', e.message]
  end
  [input, events, outcome, rows.any?(&:late)]
end

def samples
  regular = (0..3).to_a.product((-1..4).to_a, [1, 0, 2], ['none'])
  regular + %w[load read after_cell release read_and_release].map { |fault| [2, 1, 2, fault] }
end

# Only the synthetic class from the walkthrough is executed. Do not read
# an existing project index or an externally supplied realization report.
root = File.expand_path('..', __dir__)
binary = File.join(root, 'target/release/ruby-ir')
tutorial = File.read(File.join(root, 'docs/walkthrough.md'))
source = tutorial[/^class Spectrometer\n.*?^end$/m] or raise 'missing walkthrough class'
owner = 'Spectrometer'
response = Dir.mktmpdir('ruby-ir-demo') do |dir|
  Dir.mkdir(File.join(dir, 'app'))
  File.write(File.join(dir, 'app/spectrometer.rb'), source + "\n")
  invoke = lambda do |*args|
    out, status = Open3.capture2(binary, *args, chdir: dir)
    raise "command failed: #{args.first}" unless status.success?

    JSON.parse(out)
  end
  invoke.call('index', '.')
  invoke.call('realize', "#{owner}#bands", "#{owner}#coordinates")
end
data = response.fetch('data')
raise 'unexpected model' unless data.dig('verification_model', 'version') == 1 && samples.size == 77
scope = Module.new
scope.module_eval(source, 'walkthrough')
baseline = scope.const_get(owner, false)
results = {}
raise 'missing variants' unless data.fetch('variants').size == 5
data.fetch('variants').each do |variant|
  strategy = variant.fetch('strategy')
  generated = Module.new
  generated.module_eval([*variant.fetch('wrappers'), variant.fetch('support')].join("\n\n"), strategy)
  klass = Class.new { include generated }
  summary = []
  %w[bands coordinates].product(%w[owned borrowed]).each do |name, profile|
    entry = variant.fetch('verification').fetch('methods').find { |m| m.fetch('symbol') == "#{owner}##{name}" }
    report = entry.fetch('profiles').find { |p| p.fetch('profile') == profile }
    expected, actual = [baseline, klass].zip(%w[original candidate]).map do |impl, key|
      records = samples.map { |input| observe(impl, name, profile, input) }
      fingerprint = Digest::SHA256.hexdigest(JSON.generate(records))
      raise "IR/Ruby trace mismatch #{strategy} #{name} #{profile} #{key}" unless fingerprint == report.fetch("#{key}_digest")

      records
    end
    pairs = expected.zip(actual)
    counts = { 'cases' => pairs.size, 'differences' => pairs.count { |a, b| a != b },
               'effect_differences' => pairs.count { |a, b| a[1] != b[1] },
               'outcome_differences' => pairs.count { |a, b| a[2] != b[2] },
               'reads_after_release' => actual.count(&:last) }
    raise 'summary mismatch' unless report.slice(*counts.keys) == counts

    summary << counts.merge('method' => name, 'profile' => profile)
  end
  raise 'wrong gate' unless !!variant['patch'] == summary.all? { |s| s['differences'].zero? }

  results[strategy] = summary
end
puts JSON.pretty_generate(snapshot: response['snapshot'], analysis_version: response['analysis_version'],
                          profiles: results, comparisons: results.values.flatten.sum { |s| s['cases'] },
                          differences: results.values.flatten.sum { |s| s['differences'] })
