//! Find a single-output choice inside an iterator. No application names,
//! file positions or fixture text participate in recognition.
use crate::design::ir::{Report, Term, ValueId};
use ir_core::{BindingId, ExprId, Method, Op, Role, ScopeId, Span};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Serialize)]
pub struct Region {
    pub root: ExprId,
    pub span: Span,
    pub scope: ScopeId,
    pub state: BindingId,
    pub item: BindingId,
    pub output: BindingId,
    pub selector: String,
    pub operator: String,
    pub writes: [ExprId; 2],
    pub merged: ValueId,
    pub consumers: Vec<ExprId>,
    pub inputs: Vec<Value>,
    pub result: String,
    pub destinations: Vec<Value>,
    pub update: ExprId,
    getter_first: bool,
    getter_if_true: bool,
}
#[derive(Serialize)]
pub struct Variant {
    pub strategy: &'static str,
    pub replacement: String,
    pub helper: String,
}

fn read(m: &Method, id: ExprId) -> Option<BindingId> {
    match m.arena.exprs[id.0].op {
        Op::Read { binding, .. } => Some(binding),
        _ => None,
    }
}
fn getter(m: &Method, id: ExprId) -> Option<(BindingId, &str)> {
    let Op::Call {
        site,
        receiver: Some(r),
        args,
        block: None,
        setter: false,
    } = &m.arena.exprs[id.0].op
    else {
        return None;
    };
    let b = read(m, *r)?;
    let call = &m.sites[*site];
    if !args.is_empty()
        || call.safe
        || m.arena.bindings[b.0].role != Role::Parameter
        || m.arena.bindings[b.0].owner != ScopeId(1)
        || !plain(&call.name)
    {
        return None;
    }
    Some((b, &call.name))
}

fn region(m: &Method, r: &Report<'_>, id: ExprId) -> Option<Region> {
    let a = &m.arena;
    let e = &a.exprs[id.0];
    let Op::Branch { predicate, yes, no } = &e.op else {
        return None;
    };
    let ([y], [n]) = (yes.as_slice(), no.as_slice()) else {
        return None;
    };
    let assignment = |i: ExprId| match &a.exprs[i.0].op {
        Op::Write {
            binding,
            depth: 0,
            operator,
            value,
        } if operator == "=" => Some((*binding, *value)),
        _ => None,
    };
    let (output, left) = assignment(*y)?;
    let (other, right) = assignment(*n)?;
    if output != other || a.bindings[output.0].role != Role::Local {
        return None;
    }
    let Op::Call {
        site,
        receiver: Some(lhs),
        args,
        block: None,
        setter: false,
    } = &a.exprs[predicate.0].op
    else {
        return None;
    };
    let [rhs] = args.as_slice() else { return None };
    let op = &m.sites[*site].name;
    if m.sites[*site].safe || !matches!(op.as_str(), ">=" | "<=" | ">" | "<") {
        return None;
    }
    let (state, (item, selector), getter_first) = if let Some(b) = read(m, *lhs) {
        (b, getter(m, *rhs)?, false)
    } else {
        (read(m, *rhs)?, getter(m, *lhs)?, true)
    };
    if a.bindings[state.0].owner != ScopeId(0) {
        return None;
    }
    let getter_if_true = match (getter(m, left), getter(m, right)) {
        (Some(g), None) if g == (item, selector) && read(m, right) == Some(state) => true,
        (None, Some(g)) if g == (item, selector) && read(m, left) == Some(state) => false,
        _ => return None,
    };
    // Require the exact pair of reaching assignments. Textually equal locals
    // in another scope, or a later redefinition, cannot satisfy this condition.
    let merged = ValueId(r.values.iter().position(|v| {
        let Term::Phi { arms } = &v.term else {
            return false;
        };
        arms.len() == 2
            && [y, n].iter().all(|w| {
                arms.iter()
                    .any(|arm| r.values[arm.value.0].expr == Some(**w))
            })
    })?);
    let consumers: Vec<_> = r
        .events
        .iter()
        .filter(|ev| ev.kind == "read" && ev.binding == Some(output) && ev.value == merged)
        .map(|ev| ev.expr)
        .collect();
    let update = a.scopes[1].body.iter().copied().find(|&i| {
        matches!(
        &a.exprs[i.0].op,Op::Write{binding,operator,value,..}
            if *binding==state && operator=="-=" && consumers.contains(value))
    })?;
    if !r.loops[0].slots.iter().any(|slot| slot.binding == state) {
        return None;
    }
    // Follow a read through keyword arguments to its nearest consuming operation.
    let mut parents = vec![None; a.exprs.len()];
    for (i, parent) in a.exprs.iter().enumerate() {
        for child in parent.op.children() {
            parents[child.0] = Some(ExprId(i));
        }
    }
    let mut destinations = vec![];
    for &consumer in &consumers {
        let mut next = parents[consumer.0];
        while let Some(expr) = next {
            let dest = &a.exprs[expr.0];
            let (kind, name) = match &dest.op {
                Op::Group { .. } => {
                    next = parents[expr.0];
                    continue;
                }
                Op::Call { site, .. } => ("send", m.sites[*site].name.as_str()),
                Op::Write { binding, .. } => ("write", a.bindings[binding.0].name.as_str()),
                _ => ("other", ""),
            };
            destinations.push(
                json!({"read":consumer,"expr":expr,"line":dest.span.line,"kind":kind,"name":name}),
            );
            break;
        }
    }
    Some(Region {
        root: id,
        span: e.span,
        scope: e.scope,
        state,
        item,
        output,
        result: a.bindings[output.0].name.clone(),
        inputs: [state, item]
            .iter()
            .map(|b| json!({"binding":b,"name":a.bindings[b.0].name,"owner":a.bindings[b.0].owner}))
            .collect(),
        destinations,
        selector: selector.into(),
        operator: op.clone(),
        writes: [*y, *n],
        merged,
        consumers,
        update,
        getter_first,
        getter_if_true,
    })
}

pub fn regions(m: &Method) -> Result<Vec<Region>, &'static str> {
    if m.arena.scopes.len() != 2 || m.limitation.is_some() {
        return Err("expected_single_supported_block");
    }
    let crate::Provenance::Modeled(r) = crate::provenance(m, 0) else {
        return Err("unmodeled_control_flow");
    };
    if r.loops.len() != 1 || r.loops[0].selector != "each" || r.loops[0].slots.len() != 1 {
        return Err("expected_one_each_with_one_carried_write");
    }
    let matches: Vec<_> = m.arena.scopes[1]
        .body
        .iter()
        .filter_map(|&id| region(m, &r, id))
        .collect();
    if matches.is_empty() {
        return Err("no_single_output_allocation_branch");
    }
    Ok(matches)
}

fn plain(s: &str) -> bool {
    s.as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_lowercase() || *c == b'_')
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub fn helper_name(
    m: &Method,
    target: Option<&str>,
    region: &Region,
) -> Result<(String, String), &'static str> {
    let (owner, _) = m
        .symbol
        .0
        .split_once('#')
        .ok_or("expected_instance_method")?;
    if owner.contains("::") {
        return Err("namespaced_owner");
    }
    let result = &m.arena.bindings[region.output.0].name;
    let (class, method) = match target {
        Some(t) => {
            let (c, f) = t.split_once('.').ok_or("invalid_helper_symbol")?;
            (c.to_string(), f.to_string())
        }
        None => (
            format!("{owner}Allocation"),
            result.rsplit('_').next().unwrap().to_string(),
        ),
    };
    if !class.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
        || !class.bytes().all(|b| b.is_ascii_alphanumeric())
        || class == owner
        || !plain(&method)
    {
        return Err("invalid_helper_symbol");
    }
    Ok((class, method))
}

pub fn render(
    m: &Method,
    region: &Region,
    class: &str,
    method: &str,
) -> Result<Vec<Variant>, &'static str> {
    let name = |b: BindingId| m.arena.bindings[b.0].name.as_str();
    let state = name(region.state);
    let item = name(region.item);
    let output = name(region.output);
    let selector = &region.selector;
    if ![state, item, output].iter().all(|s| plain(s)) {
        return Err("unsupported_identifiers");
    }
    let get = format!("{item}.{selector}");
    let value_param = if selector == state {
        "observed_value"
    } else {
        selector.as_str()
    };
    let mut variants = vec![];
    for (strategy, param, argument, observation) in [
        ("pass_object", item, item, get.as_str()),
        ("pass_value", value_param, get.as_str(), value_param),
    ] {
        if param == state {
            continue;
        }
        let (a, b) = if region.getter_first {
            (observation, state)
        } else {
            (state, observation)
        };
        let (t, f) = if region.getter_if_true {
            (observation, state)
        } else {
            (state, observation)
        };
        let operator = &region.operator;
        let replacement = format!("{output} = {class}.{method}({state}, {argument})");
        let helper = format!(
            "# frozen_string_literal: true\n\nclass {class}\n  def self.{method}({state}, {param})\n    if {a} {operator} {b}\n      {t}\n    else\n      {f}\n    end\n  end\nend\n"
        );
        variants.push(Variant {
            strategy,
            replacement,
            helper,
        });
    }
    Ok(variants)
}
