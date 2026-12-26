//! Edges use definition-local IDs. Control dependence here means a necessary
//! branch outcome for entry, within one activation (repeat edges removed).
use super::{Kind, partition::Partition};
use crate::block_flow::{
    cfg::{Action, Graph, Route},
    reaching::DataFlow,
};
use crate::design::ir::Report;
use ir_core::{ExprId, Method, Op};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

// (producer, binding, value observed at the read) -> distinct consumer units.
pub(super) type Uses = BTreeMap<(usize, usize, usize), BTreeSet<usize>>;

pub(super) fn data_edges(p: &mut Partition, flow: &DataFlow, r: &Report<'_>) -> (Vec<Value>, Uses) {
    let mut uses = Uses::new();
    let mut links = vec![];
    let events: BTreeMap<_, _> = r.events.iter().map(|ev| (ev.node, ev)).collect();
    for read in &flow.reads {
        let Some(to) = p.owner[read.expr.0] else {
            continue;
        };
        let value = events.get(&read.node).map(|ev| ev.value);
        p.units[to]
            .read_values
            .entry(read.binding.0)
            .or_default()
            .insert(value.map(|v| v.0));
        // A Phi with alternatives produced elsewhere is not owned by any
        // single candidate, even if two later reads observe the same Phi.
        let producer = read
            .sources
            .first()
            .and_then(|s| s.expr)
            .and_then(|e| p.owner[e.0]);
        if let (Some(from), Some(v)) = (producer, value)
            && from != to
            && read
                .sources
                .iter()
                .all(|s| s.via_repeat.is_none() && s.expr.and_then(|e| p.owner[e.0]) == producer)
        {
            uses.entry((from, read.binding.0, v.0))
                .or_default()
                .insert(to);
        }
        for source in &read.sources {
            let Some(from) = source.expr.and_then(|e| p.owner[e.0]) else {
                p.units[to].inputs.insert(read.binding.0);
                p.units[to].entry_inputs.insert(read.binding.0);
                continue;
            };
            if from == to && source.via_repeat.is_none() {
                continue;
            }
            p.units[to].inputs.insert(read.binding.0);
            p.units[from].outputs.insert(read.binding.0);
            let kind = if source.via_repeat.is_some() {
                "loop_carried"
            } else {
                "data"
            };
            links.push(json!({"from":from,"to":to,"kind":kind,"binding":read.binding,
                "definition":source.expr,"read":read.expr,"value":value,"via_repeat":source.via_repeat}));
        }
    }
    (links, uses)
}

pub(super) fn structural_edges(m: &Method, p: &Partition) -> Vec<Value> {
    let mut out = vec![];
    for (i, e) in m.arena.exprs.iter().enumerate() {
        let Some(to) = p.owner[i] else { continue };
        for c in e.op.children() {
            if let Some(from) = p.owner[c.0]
                && from != to
                && !matches!(e.op, Op::Branch { .. })
            {
                out.push(json!({"from":from,"to":to,"kind":"operand","expr":c,"consumer":i}));
            }
        }
    }
    out
}

type Marks = BTreeSet<usize>;
fn intersect(target: &mut Option<Marks>, other: &Marks) {
    match target {
        None => *target = Some(other.clone()),
        Some(current) => current.retain(|v| other.contains(v)),
    }
}

pub(super) fn control_edges(p: &mut Partition, g: &Graph<'_>) -> Result<Vec<Value>, &'static str> {
    let mut out = vec![];
    let mut pending = vec![0usize; g.nodes.len()];
    let mut outgoing = vec![vec![]; g.nodes.len()];
    for (i, e) in g.edges.iter().enumerate() {
        if e.kind != Route::Repeat && g.nodes[e.from].reachable {
            pending[e.to] += 1;
            outgoing[e.from].push(i);
        }
    }
    let mut marks = vec![None::<Marks>; g.nodes.len()];
    let mut required = vec![None::<Marks>; p.units.len()];
    let mut last = vec![Marks::new(); g.nodes.len()];
    let mut ordered = BTreeSet::new();
    let mut queue = VecDeque::from([g.entry]);
    let mut budget = 500_000usize;
    while let Some(point) = queue.pop_front() {
        let n = &g.nodes[point];
        let current = marks[point].take().unwrap_or_default();
        let mut prior = std::mem::take(&mut last[point]);
        if let Some(id) = n.expr.and_then(|e| p.owner[e.0]) {
            let unit = &mut p.units[id];
            unit.reachability = "reachable";
            intersect(&mut required[id], &current);
            let effect = match n.action {
                Action::Write { .. } => unit.kind == Kind::CapturedUpdate,
                Action::Call { .. } => {
                    matches!(unit.kind, Kind::Send | Kind::StateWrite)
                        && n.expr == Some(unit.roots[0])
                }
                _ => false,
            };
            if effect {
                for &from in &prior {
                    if from != id && p.units[from].scope == n.scope {
                        ordered.insert((from, id));
                    }
                }
                prior = Marks::from([id]);
            }
        }
        for &i in &outgoing[point] {
            let e = &g.edges[i];
            budget = budget
                .checked_sub(current.len() + prior.len() + 1)
                .ok_or("dependency_budget")?;
            let mut next = current.clone();
            if matches!(
                e.kind,
                Route::Truthy | Route::Falsy | Route::First | Route::NonNil | Route::Nil
            ) {
                next.insert(i);
            }
            intersect(&mut marks[e.to], &next);
            last[e.to].extend(prior.iter().copied());
            pending[e.to] -= 1;
            if pending[e.to] == 0 {
                queue.push_back(e.to);
            }
        }
    }
    for n in &g.nodes {
        if !n.reachable
            && let Some(id) = n.expr.and_then(|e| p.owner[e.0])
            && p.units[id].reachability != "reachable"
        {
            p.units[id].reachability = "unreachable";
        }
    }
    for (to, edges) in required.into_iter().enumerate() {
        for index in edges.unwrap_or_default() {
            let e = &g.edges[index];
            if let Some(expr) = g.nodes[e.from].expr
                && let Some(from) = p.owner[expr.0]
                && from != to
            {
                let kind = if e.kind == Route::First {
                    "activation"
                } else {
                    "control"
                };
                out.push(json!({"from":from,"to":to,"kind":kind,"condition":e.kind,"expr":expr}));
            }
        }
    }
    for (from, to) in ordered {
        out.push(json!({"from":from,"to":to,"kind":"may_precede"}));
    }
    Ok(out)
}

pub(super) fn value_owners(
    r: &Report<'_>,
    p: &Partition,
    id: crate::design::ir::ValueId,
) -> BTreeSet<usize> {
    use crate::design::ir::Term;
    let mut units = BTreeSet::new();
    let mut pending = vec![id];
    let mut seen = BTreeSet::new();
    while let Some(v) = pending.pop() {
        if !seen.insert(v.0) {
            continue;
        }
        let value = &r.values[v.0];
        if let Some(ExprId(e)) = value.expr
            && let Some(unit) = p.owner[e]
        {
            units.insert(unit);
        } else if let Term::Phi { arms } = &value.term {
            pending.extend(arms.iter().map(|arm| arm.value));
        }
    }
    units
}

// Relate a single producer to both a call and a state update only when
// reaching definitions and symbolic transition evidence agree.
pub(super) fn shared_step(
    p: &Partition,
    r: &Report<'_>,
    tr: &crate::design::invariants::Transition,
    transition: usize,
    uses: &Uses,
) -> Option<Value> {
    let amount = tr.decrement?;
    let owners = value_owners(r, p, amount);
    if owners.len() != 1 {
        return None;
    }
    let producer = *owners.first()?;
    let update = p.owner[r.values[tr.result.0].expr?.0]?;
    if p.units[update].kind != Kind::CapturedUpdate {
        return None;
    }
    let output = p.units[producer].outputs.iter().find(|&&binding| {
        uses.get(&(producer, binding, amount.0))
            .is_some_and(|targets| targets.contains(&update))
    })?;
    let targets = &uses[&(producer, *output, amount.0)];
    let mut sends = BTreeSet::new();
    for call in &tr.uses {
        if call.guard == tr.guard
            && let Some(expr) = r.values[call.call.0].expr
            && let Some(id) = p.owner[expr.0]
            && targets.contains(&id)
            && matches!(p.units[id].kind, Kind::Send | Kind::StateWrite)
            && p.units[id].roots.contains(&expr)
        {
            sends.insert(id);
        }
    }
    if sends.is_empty() {
        return None;
    }
    Some(
        json!({"transition":transition,"producer":producer,"output":output,"value":amount,"guard":tr.guard,
        "sends":sends,"update":update}),
    )
}
