//! Forward may-analysis. Propagate each definition to a fixed point, stopping
//! at a strong update of the same lexical slot.
use super::cfg::{Action, Graph, Point, Route};
use super::{Limitation, Result};
use ir_core::{BindingId, ExprId, Method, Role, ScopeId};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet, VecDeque};

#[derive(Serialize)]
pub struct DataFlow<'a> {
    pub definitions: Vec<Definition>,
    pub reads: Vec<Read<'a>>,
    pub transfers: Vec<Transfer<'a>>,
}

#[derive(Serialize)]
pub struct Definition {
    node: Point,
    binding: BindingId,
    kind: &'static str,
}
#[derive(Serialize)]
pub struct Read<'a> {
    pub(crate) node: Point,
    pub(crate) expr: ExprId,
    scope: ScopeId,
    line: usize,
    pub(crate) binding: BindingId,
    name: &'a str,
    pub(crate) sources: Vec<Source>,
}
#[derive(Serialize)]
pub(crate) struct Source {
    node: Point,
    pub(crate) expr: Option<ExprId>,
    pub(crate) via_repeat: Option<ScopeId>,
}

/// Origin points for one captured binding at the three loop boundaries.
#[derive(Serialize)]
pub struct Transfer<'a> {
    scope: ScopeId,
    binding: BindingId,
    name: &'a str,
    first: Vec<Point>,
    repeat: Vec<Point>,
    after: Vec<Point>,
}

pub fn solve<'a>(m: &'a Method, g: &Graph<'_>) -> Result<DataFlow<'a>> {
    let mut successors = vec![vec![]; g.nodes.len()];
    for &edge in &g.edges {
        successors[edge.from].push(edge);
    }
    let mut definitions = vec![];
    let mut reads = vec![];
    let mut read_at = vec![None; g.nodes.len()];
    let mut transfers = BTreeMap::new();
    for node in g.nodes.iter().filter(|n| n.reachable) {
        match node.action {
            Action::Entry | Action::BlockEntry => {
                for &binding in &m.arena.scopes[node.scope.0].bindings {
                    let kind = match m.arena.bindings[binding.0].role {
                        Role::Local | Role::BlockLocal => "initial_nil",
                        _ if node.scope == ScopeId(0) => "parameter",
                        _ => "yield_parameter",
                    };
                    definitions.push(Definition {
                        node: node.id,
                        binding,
                        kind,
                    });
                }
            }
            Action::Write { binding, .. } => definitions.push(Definition {
                node: node.id,
                binding,
                kind: "write",
            }),
            Action::Read { binding } => {
                read_at[node.id] = Some(reads.len());
                reads.push(Read {
                    node: node.id,
                    expr: node.expr.expect("read expression"),
                    line: node.line,
                    binding,
                    scope: node.scope,
                    name: &m.arena.bindings[binding.0].name,
                    sources: vec![],
                });
            }
            _ => {}
        }
        if let Action::Write { binding, .. } | Action::Read { binding } = node.action {
            let slot = &m.arena.bindings[binding.0];
            let mut scope = node.scope;
            while scope != slot.owner {
                transfers
                    .entry((scope.0, binding.0))
                    .or_insert_with(|| Transfer {
                        scope,
                        binding,
                        name: &slot.name,
                        first: vec![],
                        repeat: vec![],
                        after: vec![],
                    });
                scope = m.arena.scopes[scope.0]
                    .parent
                    .expect("validated lexical ancestor");
            }
        }
    }

    let mut boundary = vec![None; g.nodes.len()];
    for l in &g.loops {
        boundary[l.call] = Some(l.scope);
        boundary[l.latch] = Some(l.scope);
        boundary[l.resume] = Some(l.scope);
    }
    let mut budget = 500_000usize;
    for def in &definitions {
        let owner = m.arena.bindings[def.binding.0].owner;
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([(def.node, None)]);
        while let Some((point, via)) = queue.pop_front() {
            if !seen.insert((point, via)) {
                continue;
            }
            budget = budget.checked_sub(1).ok_or(Limitation {
                reason: "dataflow_budget",
                expr: None,
            })?;
            let node = &g.nodes[point];
            if let Some(i) = read_at[point]
                && reads[i].binding == def.binding
            {
                reads[i].sources.push(Source {
                    node: def.node,
                    expr: g.nodes[def.node].expr,
                    via_repeat: via,
                });
            }
            if let Some(scope) = boundary[point]
                && let Some(t) = transfers.get_mut(&(scope.0, def.binding.0))
            {
                let origins = match node.action {
                    Action::Call { .. } => &mut t.first,
                    Action::Latch => &mut t.repeat,
                    Action::Resume => &mut t.after,
                    _ => unreachable!(),
                };
                if origins.last() != Some(&def.node) {
                    origins.push(def.node);
                }
            }
            for edge in &successors[point] {
                let dest = &g.nodes[edge.to];
                // A new activation redefines every slot owned by that block,
                // even when the syntactic definition point is the same.
                match dest.action {
                    Action::BlockEntry if dest.scope == owner => continue,
                    Action::Write { binding, .. } if binding == def.binding => continue,
                    Action::Resume if boundary[dest.id] == Some(owner) => continue,
                    _ => {}
                }
                // Repetition of an unrelated block (e.g. a shadowing
                // parameter) cannot carry a capture of this binding.
                if edge.kind == Route::Repeat
                    && transfers.contains_key(&(dest.scope.0, def.binding.0))
                {
                    // Each marker is an independent witness, not a full path.
                    // Never preserve the unmarked path through a back edge.
                    queue.push_back((edge.to, Some(dest.scope)));
                    if via.is_some() && via != Some(dest.scope) {
                        queue.push_back((edge.to, via));
                    }
                } else {
                    queue.push_back((edge.to, via));
                }
            }
        }
    }
    reads.sort_by_key(|r| (r.line, r.expr.0));
    Ok(DataFlow {
        definitions,
        reads,
        transfers: transfers.into_values().collect(),
    })
}
