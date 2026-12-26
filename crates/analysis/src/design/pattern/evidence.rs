//! Evidence about one occurrence. A send is not proof of mutation.
use super::terms::{Arena, Tree};
use ir_core::{BindingId, ExprId, Method, Op, Role};
use serde_json::{Value, json};
use std::collections::BTreeSet;

// A shallow, navigable projection. Full argument terms stay in the arena.
fn shape(m: &Method, id: ExprId) -> Value {
    match &m.arena.exprs[id.0].op {
        Op::Read { binding, .. } => json!({"kind":"binding","binding":binding}),
        Op::Group { form, items } => {
            let bindings: Vec<_> = items
                .iter()
                .map(|item| match m.arena.exprs[item.0].op {
                    Op::Read { binding, .. } => Some(binding),
                    _ => None,
                })
                .collect();
            json!({"kind":form,"bindings":bindings})
        }
        _ => json!({"kind":"expression","expr":id}),
    }
}

pub(super) fn describe(m: &Method, arena: &Arena, root: &Tree) -> Value {
    let a = &m.arena;
    let mut stack = vec![root];
    let mut internal = BTreeSet::new();
    let mut reads = BTreeSet::new();
    let mut writes = BTreeSet::new();
    let mut captures = BTreeSet::new();
    let mut checks = BTreeSet::new();
    let mut calls = vec![];
    let mut blocks = vec![];
    let mut jumps = vec![];
    while let Some(t) = stack.pop() {
        stack.extend(t.children.iter().rev());
        let Some(id) = t.expr else {
            if arena.terms[t.term].head["kind"] == "scope" {
                internal.insert(t.scope.0);
                let params: Vec<_> = a.scopes[t.scope.0]
                    .bindings
                    .iter()
                    .filter(|b| a.bindings[b.0].role == Role::Parameter)
                    .collect();
                blocks.push(json!({"scope":t.scope,"parameters":params}));
            }
            continue;
        };
        let expr = &a.exprs[id.0];
        match &expr.op {
            Op::Read { binding, .. } => {
                reads.insert(binding.0);
            }
            Op::Write {
                binding, operator, ..
            } => {
                writes.insert(binding.0);
                if operator != "=" {
                    reads.insert(binding.0);
                }
            }
            Op::Target { binding, .. } => {
                writes.insert(binding.0);
            }
            Op::Call {
                site,
                receiver,
                args,
                setter,
                ..
            } => {
                let name = &m.sites[*site].name;
                let receiver_binding = receiver.and_then(|e| match a.exprs[e.0].op {
                    Op::Read { binding, .. } => Some(binding),
                    _ => None,
                });
                let first = usize::from(receiver.is_some());
                let arguments: Vec<_> = t.children[first..first + args.len()]
                    .iter()
                    .map(|c| c.term)
                    .collect();
                let argument_shapes: Vec<_> = args.iter().map(|e| shape(m, *e)).collect();
                calls.push(
                    json!({"expr":id,"selector":name,"receiver_binding":receiver_binding,
                    "arguments":arguments,"argument_shapes":argument_shapes}),
                );
                checks.insert("preserve_dispatch_and_order");
                if *setter {
                    checks.insert("setter");
                }
                if matches!(m.sites[*site].receiver.as_deref(), None | Some("self")) {
                    checks.insert("original_self");
                }
            }
            Op::Jump { exit, .. } => {
                jumps.push(json!({"expr":id,"exit":exit}));
                checks.insert("control_transfer");
            }
            Op::Yield { .. } => {
                checks.insert("yield");
            }
            Op::IvarWrite { .. } | Op::IvarRead { .. } => {
                checks.insert("original_self");
            }
            Op::Group { form, .. } if matches!(form.as_str(), "array_node" | "hash_node") => {
                checks.insert("preserve_allocation_frequency");
            }
            _ => {}
        }
        if let Some((b, depth)) = expr.op.local()
            && depth > 0
        {
            captures.insert(b.0);
        }
    }
    let external = |b: &usize| !internal.contains(&a.bindings[*b].owner.0);
    reads.retain(external);
    writes.retain(external);
    captures.retain(external);
    if !writes.is_empty() {
        checks.insert("binding_write");
    }
    json!({"at":root.at(m),"reads":reads,"writes":writes,"captures":captures,
        "blocks":blocks,"calls":calls,"jumps":jumps,"review":checks})
}

pub(super) fn source(m: &Method) -> Value {
    let scopes: Vec<_> = m
        .arena
        .scopes
        .iter()
        .map(|s| json!({"parent":s.parent,"bindings":s.bindings}))
        .collect();
    let names: Vec<_> = m.arena.bindings.iter().map(|b| &b.name).collect();
    json!({"symbol":m.symbol,"scopes":scopes,"binding_names":names})
}

// Trace the implicit return of a method-local slot back to a single initial
// assignment. A receiver use (e.g. <<) is a separate observation, not a rebind.
pub(super) fn result_slot(m: &Method) -> Option<(BindingId, usize, usize)> {
    let body = &m.arena.scopes[0].body;
    let last = *body.last()?;
    let Op::Read { binding, .. } = m.arena.exprs[last.0].op else {
        return None;
    };
    if m.arena.bindings[binding.0].role != Role::Local {
        return None;
    }
    let mut writes = m
        .arena
        .exprs
        .iter()
        .enumerate()
        .filter_map(|(i, e)| match &e.op {
            Op::Write { binding: b, .. } | Op::Target { binding: b, .. } if *b == binding => {
                Some(i)
            }
            _ => None,
        });
    let first = writes.next()?;
    if writes.next().is_some() || body.first()?.0 != first {
        return None;
    }
    let Op::Write {
        operator, value, ..
    } = &m.arena.exprs[first].op
    else {
        return None;
    };
    (operator == "=").then_some((binding, value.0, last.0))
}
