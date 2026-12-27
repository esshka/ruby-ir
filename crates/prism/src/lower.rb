# frozen_string_literal: true

# One arena per definition. Prism owns the distinction between locals and sends.
class ArenaBuilder
  LEAVES = %i[integer_node float_node rational_node imaginary_node string_node symbol_node
              regular_expression_node nil_node true_node false_node self_node constant_read_node
              source_file_node source_line_node source_encoding_node].freeze
  GROUPS = %i[array_node hash_node keyword_hash_node assoc_node assoc_splat_node splat_node
              implicit_node parentheses_node statements_node interpolated_string_node
              interpolated_symbol_node interpolated_regular_expression_node embedded_statements_node
              embedded_variable_node range_node block_argument_node constant_path_node
              forwarding_arguments_node].freeze
  BARRIERS = %i[def_node class_node module_node singleton_class_node].freeze

  def initialize
    @exprs = []
    @scopes = []
    @bindings = []
    @sites = []
    @slots = []
    @limitation = nil
  end

  def build(method)
    scope(method, :method, nil)
    { arena: { exprs: @exprs, scopes: @scopes, bindings: @bindings },
      sites: @sites, limitation: @limitation }
  end

  def span(node)
    loc = node.location
    { start: loc.start_offset, end: loc.end_offset, line: loc.start_line }
  end

  # Do not walk into default expressions when collecting formal parameters.
  def formal(node, roles, defaults)
    if node.respond_to?(:name) && node.name
      roles[node.name] = :parameter
      defaults[node.name] = node.value if node.respond_to?(:value)
    elsif node.is_a?(Prism::MultiTargetNode) || node.is_a?(Prism::SplatNode)
      node.compact_child_nodes.each { |child| formal(child, roles, defaults) }
    end
  end

  def scope(node, kind, parent)
    id = @scopes.length
    roles = {}
    defaults = {}
    params = node.parameters
    case params
    when Prism::BlockParametersNode
      params.locals.each { |local| roles[local.name] = :block_local }
      params = params.parameters
    when Prism::NumberedParametersNode
      1.upto(params.maximum) { |i| roles[:"_#{i}"] = :numbered }
    when Prism::ItParametersNode
      roles[:it] = :it
    end
    if params.is_a?(Prism::ParametersNode)
      params.compact_child_nodes.each { |p| formal(p, roles, defaults) }
    end

    slots = {}
    (node.locals | roles.keys).each do |name|
      slots[name] = @bindings.length
      @bindings << { owner: id, name: name, role: roles.fetch(name, :local), default: nil }
    end
    @slots << slots
    @scopes << { kind: kind, parent: parent, bindings: slots.values,
                 parameter_source: node.parameters&.slice || '' }
    defaults.each do |name, value|
      @bindings.fetch(slots.fetch(name))[:default] = lower(value, id)
    end
    @scopes[id][:body] = sequence(node.body, id)
    id
  end

  def local(node, id)
    name, depth = node.is_a?(Prism::ItLocalVariableReadNode) ? [:it, 0] : [node.name, node.depth]
    depth.times { id = @scopes.fetch(id).fetch(:parent) }
    { binding: @slots.fetch(id).fetch(name), depth: depth }
  end

  def sequence(node, id)
    return [] unless node
    nodes = node.is_a?(Prism::StatementsNode) ? node.body : [node]
    nodes.map { |n| lower(n, id) }
  end

  def arguments(node, id)
    (node.arguments&.arguments || []).map { |arg| lower(arg, id) }
  end

  def self.receiver(node)
    text = node.receiver&.slice
    text && text.bytesize > 100 ? '<expression>' : text
  end

  def call(node, id)
    site = @sites.length
    @sites << { name: node.name, receiver: self.class.receiver(node), safe: node.safe_navigation?, span: span(node) }
    { kind: :call, site: site, setter: node.attribute_write?,
      receiver: lower(node.receiver, id), args: arguments(node, id), block: lower(node.block, id) }
  end

  def lower(node, id)
    return nil unless node
    op = operation(node, id)
    @exprs << { span: span(node), scope: id, op: op }
    @exprs.length - 1
  end

  # The slice of a heredoc is only its opening tag.
  def text(node)
    return node.slice unless node.is_a?(Prism::StringNode) && node.opening&.start_with?('<<')
    [node.opening, "\n", node.content_loc.slice, node.closing].join
  end

  # Meaning that the child nodes do not carry. Without it two different
  # programs lower to the same arena and compare as equal.
  def token(node)
    case node.type
    when :range_node then "#{'_' if node.left}#{node.operator}#{'_' if node.right}"
    when :constant_path_node then "::#{node.name}"
    when :interpolated_regular_expression_node then node.closing[1..]
    when :interpolated_string_node then node.opening if node.opening&.start_with?('<<')
    end
  end

  def operation(n, id)
    case n.type
    when :local_variable_read_node, :it_local_variable_read_node
      { kind: :read, **local(n, id) }
    when :local_variable_target_node
      { kind: :target, **local(n, id) }
    when :local_variable_write_node, :local_variable_operator_write_node,
         :local_variable_or_write_node, :local_variable_and_write_node
      { kind: :write, **local(n, id), operator: n.operator_loc.slice, value: lower(n.value, id) }
    when :instance_variable_read_node
      { kind: :ivar_read, name: n.name }
    when :instance_variable_write_node, :instance_variable_operator_write_node,
         :instance_variable_or_write_node, :instance_variable_and_write_node
      { kind: :ivar_write, name: n.name, operator: n.operator_loc.slice, value: lower(n.value, id) }
    when :call_node
      call(n, id)
    when :block_node, :lambda_node
      { kind: :block, child: scope(n, n.is_a?(Prism::LambdaNode) ? :lambda : :block, id) }
    when :if_node, :unless_node
      predicate = lower(n.predicate, id)
      main = sequence(n.statements, id)
      other = n.is_a?(Prism::IfNode) ? n.subsequent : n.else_clause
      alt = sequence(other.is_a?(Prism::ElseNode) ? other.statements : other, id)
      main, alt = alt, main if n.is_a?(Prism::UnlessNode)
      { kind: :branch, predicate: predicate, yes: main, no: alt }
    when :and_node, :or_node
      { kind: n.type == :and_node ? :and : :or, left: lower(n.left, id), right: lower(n.right, id) }
    when :return_node, :next_node, :break_node
      { kind: :jump, exit: n.type.to_s.delete_suffix('_node'), args: arguments(n, id) }
    when :yield_node
      { kind: :yield, args: arguments(n, id) }
    when *LEAVES
      { kind: :literal, form: n.type, text: text(n) }
    when *GROUPS
      { kind: :group, form: n.type, token: token(n), items: n.compact_child_nodes.map { |c| lower(c, id) } }
    else
      @limitation ||= n.type
      children = BARRIERS.include?(n.type) ? [] : n.compact_child_nodes
      { kind: :opaque, prism_kind: n.type, children: children.map { |c| lower(c, id) } }
    end
  end
end
