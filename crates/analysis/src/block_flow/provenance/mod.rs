//! Guarded symbolic propagation over the existing CFG, cut at repeat edges.
pub(crate) mod ir;
mod propagation;

use super::cfg::{self, Action, Edge, Graph, Point, Route};
use super::{Limitation, Result};
use ir::*;
use ir_core::{BindingId, ExprId, Method, ScopeId};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Provenance<'a> {
    Modeled(Report<'a>),
    Unknown { limitation: Limitation },
}

pub fn provenance(m: &Method, iterations: u8) -> Provenance<'_> {
    match run(m, iterations) {
        Ok(report) => Provenance::Modeled(report),
        Err(limitation) => Provenance::Unknown { limitation },
    }
}

#[derive(Clone)]
struct State {
    guard: ValueId,
    env: BTreeMap<usize, ValueId>,
}
impl State {
    fn select(&self, bindings: &[BindingId]) -> Vec<ValueId> {
        bindings.iter().map(|b| self.env[&b.0]).collect()
    }
}

struct Schedule {
    order: Vec<Point>,
    outgoing: Vec<Vec<Edge>>,
}
impl Schedule {
    // Only iterator back edges form cycles in this CFG.
    fn new(g: &Graph<'_>) -> Result<Self> {
        let mut outgoing = vec![vec![]; g.nodes.len()];
        let mut pending = vec![0usize; g.nodes.len()];
        for &edge in &g.edges {
            if edge.kind != Route::Repeat && g.nodes[edge.from].reachable {
                outgoing[edge.from].push(edge);
                pending[edge.to] += 1;
            }
        }
        let mut queue = VecDeque::from([g.entry]);
        let mut order = vec![];
        while let Some(n) = queue.pop_front() {
            order.push(n);
            for e in &outgoing[n] {
                pending[e.to] -= 1;
                if pending[e.to] == 0 {
                    queue.push_back(e.to);
                }
            }
        }
        if order.len() != g.nodes.iter().filter(|n| n.reachable).count() {
            return Err(Limitation {
                reason: "unexpected_cycle",
                expr: None,
            });
        }
        Ok(Self { order, outgoing })
    }
}

struct LoopState {
    bindings: Vec<BindingId>,
    initial: Option<State>,
    current: Option<State>,
    latch: Option<State>,
    after: Option<State>,
    outcomes: Vec<Outcome>,
}

struct Engine<'a> {
    m: &'a Method,
    values: Vec<Value<'a>>,
    events: Vec<Event>,
    // Separate tables keep the pre-write read for compound assignments.
    results: Vec<Option<ValueId>>,
    old: Vec<Option<ValueId>>,
    iteration: Option<u8>,
    work: usize,
}

fn run(m: &Method, iterations: u8) -> Result<Report<'_>> {
    if iterations > 8 {
        return Err(Limitation {
            reason: "iteration_budget",
            expr: None,
        });
    }
    with_graph(m, &cfg::build(m)?, iterations)
}

pub(crate) fn with_graph<'a>(
    m: &'a Method,
    graph: &Graph<'a>,
    iterations: u8,
) -> Result<Report<'a>> {
    let schedule = Schedule::new(graph)?;
    let mut mutated = vec![BTreeSet::new(); m.arena.scopes.len()];
    for n in graph.nodes.iter().filter(|n| n.reachable) {
        if let Action::Write { binding, .. } = n.action {
            let owner = m.arena.bindings[binding.0].owner;
            let mut s = n.scope;
            while s != owner {
                mutated[s.0].insert(binding.0);
                s = m.arena.scopes[s.0]
                    .parent
                    .expect("validated lexical ancestor");
            }
        }
    }
    let mut states: Vec<_> = mutated
        .into_iter()
        .map(|bs| LoopState {
            bindings: bs.into_iter().map(BindingId).collect(),
            initial: None,
            current: None,
            latch: None,
            after: None,
            outcomes: vec![],
        })
        .collect();
    let mut engine = Engine {
        m,
        values: vec![Value {
            expr: None,
            iteration: None,
            term: Term::Always,
        }],
        events: vec![],
        results: vec![None; m.arena.exprs.len()],
        old: vec![None; m.arena.exprs.len()],
        iteration: None,
        work: 0,
    };
    engine.propagate(graph, &schedule, &mut states, None)?;
    // A terminal conditional need not feed an assignment or a send. Materialize
    // its result too when no jump can bypass the expression.
    let terminal_branch = match m.arena.scopes[0].body.last() {
        Some(&id)
            if matches!(m.arena.exprs[id.0].op, ir_core::Op::Branch { .. })
                && !m
                    .arena
                    .exprs
                    .iter()
                    .any(|e| matches!(e.op, ir_core::Op::Jump { .. })) =>
        {
            Some(engine.value(id)?)
        }
        _ => None,
    };
    let mut loops = vec![];
    for l in graph.loops.iter().filter(|l| graph.nodes[l.call].reachable) {
        let s = &mut states[l.scope.0];
        let initial = s.initial.take().expect("reachable iterator");
        let current = s.current.take().expect("reachable entry");
        let after = s.after.take().expect("empty edge reaches resume");
        let slots = s
            .bindings
            .iter()
            .map(|&b| Slot {
                binding: b,
                name: &m.arena.bindings[b.0].name,
                initial: initial.env[&b.0],
                current: current.env[&b.0],
                next: s.latch.as_ref().map(|v| v.env[&b.0]),
                after: after.env[&b.0],
            })
            .collect();
        let mut summary = Recurrence {
            scope: l.scope,
            call: graph.nodes[l.call].expr.unwrap(),
            selector: l.selector,
            slots,
            outcomes: std::mem::take(&mut s.outcomes),
            next_guard: s.latch.take().map(|s| s.guard),
            after_guard: after.guard,
            preview: vec![],
            preview_limitation: None,
        };
        // Preview is local to a leaf loop. Outer loop inputs stay symbolic.
        if iterations > 0
            && graph
                .loops
                .iter()
                .any(|inner| graph.nodes[inner.call].scope == l.scope)
        {
            summary.preview_limitation = Some("nested_iterator");
        } else {
            let mut seed = initial;
            for index in 1..=iterations {
                engine.iteration = Some(index);
                let inputs = seed.select(&states[l.scope.0].bindings);
                let has = engine.push(
                    Some(summary.call),
                    Term::HasItem {
                        scope: l.scope,
                        stage: "preview",
                        expected: true,
                    },
                )?;
                seed.guard = engine.all(seed.guard, has)?;
                let guard = seed.guard;
                engine.propagate(graph, &schedule, &mut states, Some((l.entry, seed)))?;
                let s = &mut states[l.scope.0];
                let next = s.latch.take();
                summary.preview.push(Iteration {
                    index,
                    guard,
                    inputs,
                    outcomes: std::mem::take(&mut s.outcomes),
                    next_guard: next.as_ref().map(|v| v.guard),
                    next: next.as_ref().map(|v| v.select(&s.bindings)),
                });
                let Some(state) = next else { break };
                seed = state;
            }
        }
        loops.push(summary);
    }
    Ok(Report {
        terminal_branch,
        model: graph.model,
        values: engine.values,
        events: engine.events,
        loops,
    })
}
