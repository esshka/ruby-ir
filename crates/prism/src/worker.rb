# frozen_string_literal: true
require 'digest'
require 'json'
require 'prism'
STDOUT.sync = true
puts JSON.generate(protocol: 4, ruby: RUBY_VERSION, prism: Prism::VERSION)


class Lower
  VISIBILITY = %i[private public protected module_function private_class_method public_class_method].freeze
  # The block of these calls is the body of a new class or module.
  FACTORIES = {Data: :define, Struct: :new, Class: :new, Module: :new}.freeze
  CONSTANT_PATH = /\A(?:::)?[A-Z]\w*(?:::[A-Z]\w*)*\z/

  def initialize
    @methods = []
    @recorded = {}
    @mentions = []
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
    symbol = "#{owner}#{sep}#{m.name}"
    body = ArenaBuilder.new.build(m)
    # The slice of an endless definition does not contain its heredoc. The arena does.
    source = JSON.generate([m.slice, body[:arena][:exprs].map { |e| e[:op] }])
    @recorded[m.location.start_offset] = symbol
    @methods << { symbol: symbol, span: span(m), digest: Digest::SHA256.hexdigest(source), **body }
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

  def factory_body(call)
    return unless call.is_a?(Prism::CallNode) && call.receiver.is_a?(Prism::ConstantReadNode)
    call.block.body if FACTORIES[call.receiver.name] == call.name && call.block.is_a?(Prism::BlockNode)
  end

  # A block does not open a constant scope, so `cref` can differ from `owner`.
  def scan(body,owner,singleton=false,cref=owner)
    return if body.nil?
    unless body.is_a?(Prism::StatementsNode)
      @diagnostics << "dynamic scope L#{body.location.start_line}"
      return
    end
    body.body.each do |n|
      case n
      when Prism::ClassNode,Prism::ModuleNode
        path=n.constant_path.slice
        unless path.match?(CONSTANT_PATH)
          @diagnostics << "unsupported constant L#{n.location.start_line}"
          next
        end
        name=qualify(path,cref)
        @constants << name
        scan(n.body,name)
      when Prism::ConstantWriteNode,Prism::ConstantPathWriteNode
        path=n.is_a?(Prism::ConstantWriteNode) ? n.name.to_s : n.target.slice
        name=qualify(path,cref)
        @constants << name unless singleton
        if !singleton && (members=factory_body(n.value))
          scan(members,name,false,cref)
        elsif n.slice.match?(/\bdef\s/)
          @diagnostics << "conditional definition L#{n.location.start_line}"
        end
      when Prism::SingletonClassNode
        if n.expression.is_a?(Prism::SelfNode) && !singleton
          scan(n.body,owner,true,cref)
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

  # Names that no call site of a method record holds: sends in class bodies and
  # task blocks, and literals that can name a method or a column.
  def mention(node,within,call=nil)
    outside=!within.match?(/[#.]/)
    add=lambda do |kind,name,from=call|
      @mentions << {kind: kind, in: within, name: name, line: node.location.start_line,
                    receiver: from && ArenaBuilder.receiver(from), via: (from.name if kind != :send && from)}
    end
    case node
    when Prism::ClassNode,Prism::ModuleNode
      path=node.constant_path.slice
      within=qualify(path,within) if path.match?(CONSTANT_PATH)
    when Prism::DefNode then within=@recorded.fetch(node.location.start_offset,within)
    when Prism::CallNode
      add.call(:send,node.name,node) if outside
      mention(node.receiver,within) if node.receiver
      [node.arguments,node.block].compact.each { |child| mention(child,within,node) }
      return
    when Prism::BlockNode,Prism::LambdaNode then call=nil
    when Prism::AssocNode
      return mention(node.value,within,call) if node.key.is_a?(Prism::SymbolNode)
    when Prism::SymbolNode
      add.call(:symbol,node.unescaped) if (call || outside) && node.unescaped.match?(/\A[A-Za-z_]\w*[?!=]?\z/)
    when Prism::StringNode
      add.call(:string,node.unescaped) if outside && node.unescaped.match?(/\A[a-z_]\w*\z/)
    end
    node.compact_child_nodes.each { |child| mention(child,within,call) }
  end

  def parse(text)
    parsed=Prism.parse(text)
    raise parsed.errors.map { |e| "L#{e.location.start_line} #{e.message}" }.join(', ') unless parsed.success?
    scan(parsed.value.statements,'Object')
    mention(parsed.value,'Object')
    {methods:@methods,constants:@constants.uniq,mentions:@mentions,diagnostics:@diagnostics}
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
