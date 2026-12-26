# frozen_string_literal: true
require 'json'
require 'prism'
STDOUT.sync = true
puts JSON.generate(protocol: 3, ruby: RUBY_VERSION, prism: Prism::VERSION)


class Lower
  VISIBILITY = %i[private public protected module_function private_class_method public_class_method].freeze

  def initialize
    @methods = []
    @constants = []
    @diagnostics = []
  end

  def span(n)
    l = n.location
    {start: l.start_offset, end: l.end_offset, line: l.start_line}
  end

  def method_record(m,owner,singleton)
    if m.receiver && !m.receiver.is_a?(Prism::SelfNode)
      @diagnostics << "dynamic def receiver L#{m.location.start_line}"
      return
    end
    sep = singleton || m.receiver ? '.' : '#'
    @methods << { symbol: "#{owner}#{sep}#{m.name}", span: span(m), **ArenaBuilder.new.build(m) }
  end

  def qualify(path,owner)
    path.start_with?('::') || owner=='Object' ? path.delete_prefix('::') : "#{owner}::#{path}"
  end

  # `private memoize def x` passes the definition through both sends.
  def wrapped(call,names=[])
    (call.arguments&.arguments || []).flat_map do |arg|
      case arg
      when Prism::DefNode then [[arg,names+[call.name]]]
      when Prism::CallNode then wrapped(arg,names+[call.name])
      else []
      end
    end
  end

  def scan(body,owner,singleton=false)
    return if body.nil?
    unless body.is_a?(Prism::StatementsNode)
      @diagnostics << "dynamic scope L#{body.location.start_line}"
      return
    end
    body.body.each do |n|
      case n
      when Prism::ClassNode,Prism::ModuleNode
        path=n.constant_path.slice
        unless path.match?(/\A(?:::)?[A-Z]\w*(?:::[A-Z]\w*)*\z/)
          @diagnostics << "unsupported constant L#{n.location.start_line}"
          next
        end
        name=qualify(path,owner)
        @constants << name
        scan(n.body,name)
      when Prism::ConstantWriteNode,Prism::ConstantPathWriteNode
        path=n.is_a?(Prism::ConstantWriteNode) ? n.name.to_s : n.target.slice
        @constants << qualify(path,owner) unless singleton
        @diagnostics << "conditional definition L#{n.location.start_line}" if n.slice.match?(/\bdef\s/)
      when Prism::SingletonClassNode
        if n.expression.is_a?(Prism::SelfNode) && !singleton
          scan(n.body,owner,true)
        else
          @diagnostics << "dynamic singleton L#{n.location.start_line}"
        end
      when Prism::DefNode then method_record(n,owner,singleton)
      when Prism::CallNode
        definitions=wrapped(n)
        definitions.each do |definition,names|
          method_record(definition,owner,singleton)
          other=names-VISIBILITY
          @diagnostics << "definition wrapped by #{other.join(', ')} L#{definition.location.start_line}" if other.any?
        end
        if n.block.is_a?(Prism::BlockNode) && n.block.slice.match?(/\bdef\s/)
          @diagnostics << "definitions inside DSL block L#{n.location.start_line}"
        elsif definitions.empty? && n.slice.match?(/\bdef\s/)
          @diagnostics << "unsupported definition L#{n.location.start_line}"
        end
      else
        @diagnostics << "conditional definition L#{n.location.start_line}" if n.slice.match?(/\bdef\s/)
      end
    end
  end
  def parse(text)
    parsed=Prism.parse(text)
    raise parsed.errors.map { |e| "L#{e.location.start_line} #{e.message}" }.join(', ') unless parsed.success?
    scan(parsed.value.statements,'Object')
    {methods:@methods,constants:@constants.uniq,diagnostics:@diagnostics}
  end
end

STDIN.each_line do |line|
  begin
    payload=JSON.parse(line)
    puts JSON.generate(ok:Lower.new.parse(payload.fetch('text')))
  rescue StandardError, SystemStackError => e
    puts JSON.generate(error:e.message)
  end
end
