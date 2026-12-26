//! Discover structural responsibilities. No business labels are inferred.
pub mod abstractions;
pub mod assignment;
mod links;
mod partition;
pub mod simulation;

use super::{Catalog, effects, invariants, ir::Report, simplify};
use crate::block_flow::{BlockFlow, provenance};
use ir_core::{ExprId, Method, Op, ScopeId};
use links::value_owners;
use partition::Partition;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    StateSeed,
    LocalValue,
    ConditionalWrite,
    IterationSource,
    Iteration,
    SkipGuard,
    StopGuard,
    ReturnGuard,
    ValueChoice,
    BranchControl,
    Send,
    StateWrite,
    CapturedUpdate,
    Jump,
    Expression,
    Opaque,
}

#[derive(Clone, Serialize)]
struct ContractRole {
    contract: usize,
    role: &'static str,
    value: usize,
}

#[derive(Serialize)]
struct Unit {
    id: usize,
    kind: Kind,
    scope: ScopeId,
    roots: Vec<ExprId>,
    expressions: Vec<ExprId>,
    lines: BTreeSet<usize>,
    inputs: BTreeSet<usize>,
    #[serde(skip)]
    entry_inputs: BTreeSet<usize>,
    #[serde(skip)]
    read_values: BTreeMap<usize, BTreeSet<Option<usize>>>,
    outputs: BTreeSet<usize>,
    reachability: &'static str,
    observations: Vec<effects::Observation>,
    contract_roles: Vec<ContractRole>,
}
impl Unit {
    fn has_barrier(&self, m: &Method) -> bool {
        self.expressions.iter().any(|e| {
            matches!(
                m.arena.exprs[e.0].op,
                Op::Jump { .. }
                    | Op::IvarWrite { .. }
                    | Op::Call { setter: true, .. }
                    | Op::Write { depth: 1.., .. }
                    | Op::Block { .. }
                    | Op::Opaque { .. }
            )
        })
    }

    fn new(id: usize, kind: Kind, scope: ScopeId, root: ExprId) -> Self {
        Self {
            id,
            kind,
            scope,
            roots: vec![root],
            expressions: vec![],
            lines: BTreeSet::new(),
            inputs: BTreeSet::new(),
            entry_inputs: BTreeSet::new(),
            read_values: BTreeMap::new(),
            outputs: BTreeSet::new(),
            reachability: "untracked",
            observations: vec![],
            contract_roles: vec![],
        }
    }
}

// Invariant evidence spans several responsibilities. Attribute the witness,
// update and downstream use separately; a send is not proof of persistence.
fn contracts(
    m: &Method,
    r: &Report<'_>,
    p: &mut Partition,
    catalog: &Catalog,
    uses: &links::Uses,
) -> Value {
    let groups = effects::groups(m, r, catalog);
    let simple = simplify::simplify(r, &groups);
    let discoveries = invariants::discover(r, &simple);
    let mut paths = vec![];
    for (index, d) in discoveries.iter().enumerate() {
        let mut roles = BTreeSet::new();
        let mut mark = |role: &'static str, v| {
            for unit in value_owners(r, p, v) {
                roles.insert((unit, role, v.0));
            }
        };
        mark("initial", d.initial);
        let mut shared_steps = vec![];
        for (transition, tr) in d.transitions.iter().enumerate() {
            if let Some(step) = links::shared_step(p, r, tr, transition, uses) {
                shared_steps.push(step);
            }
            if tr.result != d.current {
                mark("update", tr.result);
            }
            if let Some(amount) = tr.decrement {
                mark("decrement_source", amount);
            }
            if let Some(witness) = tr.bound_witness {
                mark("bound_witness", witness);
            }
            for call in &tr.uses {
                mark("shared_argument", call.call);
            }
        }
        let mut by_role = BTreeMap::<_, BTreeSet<_>>::new();
        for (unit, role, value) in roles {
            by_role.entry(role).or_default().insert(unit);
            p.units[unit].contract_roles.push(ContractRole {
                contract: index,
                role,
                value,
            });
        }
        paths.push(json!({"contract":index,"binding":d.binding,"units_by_role":by_role,"shared_steps":shared_steps}));
    }
    json!({"state_paths":paths,"state_contracts":discoveries,"stability_groups":groups,"lookup_truncated":catalog.truncated})
}

#[derive(Serialize)]
struct Boundary {
    unit: usize,
    roots: Vec<ExprId>,
    reason: &'static str,
    inputs: BTreeSet<usize>,
    output: usize,
    value: usize,
    consumers: BTreeSet<usize>,
    contract_roles: Vec<ContractRole>,
    requires_effect_review: bool,
}

// Both projections use the same partition and symbolic identities.
#[derive(Serialize)]
struct Discovery {
    #[serde(flatten)]
    metadata: Value,
    units: Vec<Unit>,
    edges: Vec<Value>,
    boundaries: Vec<Boundary>,
}

fn complete(
    m: &Method,
    mut p: Partition,
    mut result: Value,
    edges: Vec<Value>,
    uses: links::Uses,
) -> Discovery {
    for observation in effects::summarize(m).observations {
        if let Some(unit) = p.owner[observation.expr.0] {
            p.units[unit].observations.push(observation);
        }
    }
    let bindings: Vec<_> = m
        .arena
        .bindings
        .iter()
        .enumerate()
        .map(|(id, b)| json!({"id":id,"name":b.name,"owner":b.owner,"role":b.role}))
        .collect();
    let mut boundaries = vec![];
    for ((unit, output, value), consumers) in uses {
        if consumers.len() < 2 {
            continue;
        }
        let u = &p.units[unit];
        if u.reachability != "reachable"
            || !matches!(u.kind, Kind::ValueChoice | Kind::LocalValue)
            || u.outputs.len() != 1
            || u.has_barrier(m)
        {
            continue;
        }
        let roles: Vec<_> = u
            .contract_roles
            .iter()
            .filter(|role| role.value == value)
            .cloned()
            .collect();
        boundaries.push(Boundary {
            unit,
            roots: u.roots.clone(),
            reason: "single_output_multiple_consumers",
            inputs: u.inputs.clone(),
            output,
            value,
            consumers,
            contract_roles: roles,
            requires_effect_review: !u.observations.is_empty(),
        });
    }
    result["bindings"] = json!(bindings);
    Discovery {
        metadata: result,
        units: p.units,
        edges,
        boundaries,
    }
}

fn partial(m: &Method, reason: Value) -> Discovery {
    let p = Partition::build(m, None, None);
    complete(
        m,
        p,
        json!({"status":"lexical_only","limitation":reason,"state_paths":[],"state_contracts":[],"stability_groups":[]}),
        vec![],
        links::Uses::new(),
    )
}

pub fn discover(m: &Method, catalog: &Catalog) -> Value {
    json!(analyze(m, catalog))
}

fn analyze(m: &Method, catalog: &Catalog) -> Discovery {
    let (graph, data) = match crate::block_flow(m) {
        BlockFlow::Unknown { limitation } => return partial(m, json!(limitation)),
        BlockFlow::Modeled { graph, data } => (graph, data),
    };
    let report = match provenance::with_graph(m, &graph, 0) {
        Err(limitation) => return partial(m, json!(limitation)),
        Ok(r) => r,
    };
    let mut p = Partition::build(m, Some(&report), Some(&data));
    let mut edges = links::structural_edges(m, &p);
    let (data_edges, uses) = links::data_edges(&mut p, &data, &report);
    edges.extend(data_edges);
    match links::control_edges(&mut p, &graph) {
        Ok(control) => edges.extend(control),
        Err(reason) => return partial(m, json!({"reason":reason})),
    }
    let mut result = contracts(m, &report, &mut p, catalog, &uses);
    result["status"] = json!("modeled");
    result["model"] = json!(graph.model);
    complete(m, p, result, edges, uses)
}
