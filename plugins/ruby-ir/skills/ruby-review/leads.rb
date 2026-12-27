# frozen_string_literal: true

# Places that a diff does not show. Usage: leads.rb BASE [HEAD], in the Ruby project.
# Without HEAD it reviews the working tree. Nothing is written to the project.
require 'json'
require 'open3'
require 'tmpdir'

LIMIT = 25 # printed lines per section. leads.txt has all of them.
VIEWS = %w[*.erb *.haml *.slim *.jbuilder].freeze
SKIP = %w[:!spec :!test :!db :!vendor].freeze
# A constant with its namespace, or a method name after a receiver or in a symbol.
USE = /((?:[A-Z]\w*::)+[A-Z]\w*)|(?:\.|(?<!:):)([a-z_]\w*[?!]?)/
# Many classes have these, so a caller with an unknown receiver says nothing.
COMMON = %w[call execute initialize perform run].freeze

def run(*command)
  output, error, status = Open3.capture3(*command)
  # `git grep` exits with 1 if it finds nothing.
  abort "#{command.first(3).join(' ')}: #{error}" unless status.success? || (command[1] == 'grep' && error.empty?)
  output.force_encoding('UTF-8').scrub
end

def uses(text) = text.scan(USE).flatten.compact

def word(name) = /(?<![\w@])#{Regexp.escape(name)}(?![\w?!:])/

# Net number of removed uses for each name, and the positions of the added lines.
def parse_diff(base, head)
  removed = Hash.new(0)
  added = {}
  path = line = nil
  run('git', 'diff', '-U0', '--no-ext-diff', '--no-prefix', base, *head, '--', '.', *SKIP).each_line do |text|
    case text
    when /\A\+\+\+ (.+)/ then path = $1.strip
    when /\A--- / then next
    when /\A@@ .*\+(\d+)/ then line = $1.to_i
    when /\A-/ then uses(text).each { |name| removed[name] += 1 }
    when /\A\+/
      uses(text).each { |name| removed[name] -= 1 }
      added["#{path}:#{line}"] = true
      line += 1
    end
  end
  [removed, added]
end

# Lines with one of the names, as [file, line number, text].
def search(names, files, head)
  return [] if names.empty?

  patterns = names.flat_map { |name| ['-e', name] }
  run('git', 'grep', '-nIwF', '--full-name', *patterns, *head, '--', *files, *SKIP).lines.map do |line|
    line = line.delete_prefix("#{head.first}:") if head.any?
    line.chomp.split(':', 3)
  end
end

def show((file, number, text)) = "  #{file}:#{number}: #{text.strip[0, 140]}"

def place(site) = "#{site['in']} #{site['path']}:#{site['line']}"

def outside(method)
  name = method['symbol'][/[#.](.+)/, 1]
  callers = method['callers'].reject { |c| c['in_diff'] || (COMMON.include?(name) && c['unresolved_receiver']) }
  callers.map { |c| "  #{place(c)}" }.uniq
end

def contracts(report, head, added)
  affected = report['methods'].select { |m| m['parameters'] || m['change'] == 'removed' }
  names = affected.to_h { |m| [m['symbol'], m['symbol'][/[#.](.+)/, 1]] }
  views = search(names.values.grep(/_/).uniq, VIEWS, head).reject { |file, number,| added["#{file}:#{number}"] }
  callers = affected.to_h do |m|
    new = report['classes'].find { |c| m['symbol'] == "#{c['owner']}#initialize" }.to_h.fetch('uses', [])
    new = new.select { |u| u['name'] == 'new' && !u['in_diff'] }.map { |u| "  #{place(u)}" }
    in_views = names[m['symbol']].include?('_') ? views.select { |v| v[2].match?(word(names[m['symbol']])) } : []
    [m, new + outside(m) + (in_views.size > 8 ? [] : in_views.map { |v| show(v) })]
  end
  open, closed = callers.partition { |_, lines| lines.any? }
  result = open.sort_by { |m, _| m['parameters'] ? 0 : 1 }.flat_map do |m, lines|
    change = m['parameters'] ? "(#{m['parameters'].values_at('before', 'after').join(') -> (')})" : 'removed'
    ["#{m['symbol']} #{change.gsub(/\s+/, ' ')}", *lines]
  end
  result << "No callers left outside the diff: #{closed.map { |m, _| m['symbol'] }.join(', ')}" if closed.any?
  result
end

def local?(name, texts)
  bare = /(?<![\w.:@])#{Regexp.escape(name)}(?![\w?!:])/
  texts.any? { |t| t.match?(/#{bare}\s*(?:\|\|)?=(?![=~])|def [\w.?!]+[( ].*#{bare}|\|[^|]*#{bare}[^|]*\|/) }
end

# Names that the diff replaces in some places and that unchanged lines still use.
def leftovers(removed, added, head)
  names = removed.select { |name, count| count > 1 && name.match?(/_|::/) }
  left = names.keys.to_h { |name| [name, []] }
  search(names.keys, ['*.rb', '*.rake', *VIEWS], head).group_by(&:first).each_value do |lines|
    texts = lines.map(&:last)
    names.each_key do |name|
      next if texts.none? { |text| text.include?(name) }

      # A bare word counts only if the file has no local variable with this name.
      local = local?(name, texts)
      left[name] += lines.select do |file, number, text|
        next if added["#{file}:#{number}"] || text.match?(/\A\s*(?:#|def (?:self\.)?#{Regexp.escape(name)}(?!\w))/)

        local ? uses(text).include?(name) : text.match?(word(name))
      end
    end
  end
  few = left.select { |_, lines| lines.size.between?(1, 12) }
  few.sort_by { |name, lines| [-names[name].fdiv(lines.size), name] }.flat_map do |name, lines|
    ["#{name}: replaced #{names[name]} times, still used #{lines.size} times", *lines.map { |line| show(line) }]
  end
end

def skipped_callbacks(report)
  strong, weak = report['callback_skips']['elsewhere'].partition { |w| w['matched'].size > 1 }
  strong.map { |w| "#{place(w)} #{w['selector']} sets #{w['matched'].join(', ')}" } +
    weak.group_by { |w| w['matched'].first }.map do |column, writes|
      "Set only `#{column}`: #{writes.map { |w| "#{w['path']}:#{w['line']}" }.join(', ')}"
    end
end

def behavior(report)
  same = report['methods'].select { |m| m['change'] == 'changed' && !m['parameters'] && outside(m).any? }
  same.group_by { |m| outside(m) }.flat_map { |callers, methods| [methods.map { |m| m['symbol'] }.join(', '), *callers] }
end

def section(title, lines, limit)
  lines = ['(none)'] if lines.empty?
  hidden = lines.size - limit
  "\n# #{title}\n#{lines.first(limit).join("\n")}#{"\n(#{hidden} more lines in leads.txt)" if hidden.positive?}\n"
end

base, *head = ARGV
abort 'usage: leads.rb BASE [HEAD]' unless base && head.size < 2
folder = Dir.mktmpdir('ruby-review')
source = head.empty? ? ['--db', "#{folder}/index.sqlite3", 'review', base] : ['review', base, '--head', *head]
json = run('ruby-ir', *source)
File.write("#{folder}/review.json", json)
report = JSON.parse(json)['data']
start = report['base']['commit']
removed, added = parse_diff(start, head)

summary = "#{start[0, 10]}..#{head.first || 'working tree'}: " \
          "#{report['files'].size} files, #{report['methods'].size} methods\n"
sections = {
  'Removed, or new parameters: callers that the diff did not change' => contracts(report, head, added),
  'Leftovers: names that the diff replaces in some places, and unchanged lines that still use them' =>
    leftovers(removed, added, head),
  'Old writes that skip callbacks and validations, and set a column that the new code watches' =>
    skipped_callbacks(report),
  'Same parameters, new behavior: callers that the diff did not change' => behavior(report),
  'Files with definitions that the index could not read' =>
    report['files'].reject { |f| f['notes'].empty? }.map { |f| "#{f['path']}: #{f['notes'].join('; ')}" }
}
view = ->(limit) { summary + sections.map { |title, lines| section(title, lines, limit) }.join }
File.write("#{folder}/leads.txt", view.call(100_000))
puts view.call(LIMIT)
puts <<~TEXT

  Diff: git diff #{[start[0, 10], *head].join(' ')}
  Files: #{folder}/leads.txt (all leads), #{folder}/review.json (callers of each method)
  Ruby: #{RbConfig.ruby} (for your own scripts)
TEXT
