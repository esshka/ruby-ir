//! Evidence for potential domain abstractions. Membership is inferred before
//! consulting any extraction template, class name or architecture simulator.
mod groups;
pub mod similarity;

use super::{Catalog, Discovery, Kind, analyze, assignment::Inventory, simulation};
use groups::{Graph, Group, Ids};
use ir_core::{Method, Op};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn evaluate(model: &Result<simulation::Model, &str>, d: &Discovery, g: &Group) -> Value {
    if g.states.len() > 1 {
        return json!({"status":"unsupported","reason":"multiple_state_slots"});
    }
    let model = match model {
        Ok(m) => m,
        Err(reason) => return json!({"status":"unsupported","reason":reason}),
    };
    let plan = model.custom(
        d,
        g.members.keys().copied().collect(),
        g.states.first().copied(),
    );
    if plan["status"] == "blocked" {
        return json!({"status":"blocked","target":model.target,"blockers":plan["blockers"],"edge":plan["edge"]});
    }
    json!({"status":plan["status"],"target":model.target,"behavior":plan["behavior"],
        "metrics":plan["metrics"],"interfaces":plan["interfaces"],"obligations":plan["obligations"]})
}

fn contract_evidence(
    d: &Discovery,
    g: &Group,
    contracts: Ids,
    checks: &mut BTreeSet<&'static str>,
) -> Vec<Value> {
    let mut evidence = vec![];
    for contract in contracts {
        let c = &d.metadata["state_contracts"][contract];
        let mut inside = vec![];
        let mut outside = vec![];
        for u in &d.units {
            for role in &u.contract_roles {
                if role.contract != contract {
                    continue;
                }
                let item = json!({"unit":u.id,"role":role.role,"value":role.value});
                if g.has(u.id) {
                    inside.push(item);
                } else {
                    outside.push(item);
                }
            }
        }
        if !outside.is_empty() {
            checks.insert("preserve_external_contract_roles");
        }
        if c["gaps"].as_array().is_some_and(|v| !v.is_empty()) {
            checks.insert("review_contract_gaps");
        }
        let laws: Vec<_> = c["candidates"]
            .as_array()
            .expect("candidates")
            .iter()
            .map(|v| &v["law"])
            .collect();
        evidence.push(
            json!({"contract":contract,"binding":c["binding"],"inside":inside,"outside":outside,
            "conditional_laws":laws,"gaps":c["gaps"]}),
        );
    }
    evidence
}

// The post-loop value can have many reaching definitions. Compare the value
// at the read with the contract's after value, not with a writer's expression.
fn external_access(d: &Discovery, g: &Group, readers: &Ids) -> (Ids, Vec<Value>) {
    let mut after_only = Ids::new();
    let mut observations = vec![];
    for &unit in readers {
        let u = &d.units[unit];
        let mut all_after = true;
        for &b in u.inputs.intersection(&g.states) {
            let values = &u.read_values[&b];
            for &value in values {
                let contract = value.and_then(|v| {
                    g.contracts.iter().find(|&&i| {
                        let c = &d.metadata["state_contracts"][i];
                        c["binding"] == b && c["after"] == v
                    })
                });
                all_after &= contract.is_some();
                observations
                    .push(json!({"unit":unit,"binding":b,"value":value,"after_contract":contract}));
            }
        }
        if all_after {
            after_only.insert(unit);
        }
    }
    (after_only, observations)
}

// Summarize the unmodified graph. A simulation can later split a predicate
// from a jump or the initial read from storage and thus change the cut.
fn describe(m: &Method, graph: &Graph<'_>, g: &Group) -> Value {
    let d = graph.d;
    let mut internal = vec![];
    let mut crossing = vec![];
    let mut types = BTreeMap::<_, usize>::new();
    let mut inputs = Ids::new();
    let mut outputs = Ids::new();
    let mut external_reads = Ids::new();
    let mut external_writes = Ids::new();
    let mut foreign_writes = Ids::new();
    let mut external_effects = Ids::new();
    let mut checks = BTreeSet::new();
    let mut contracts = g.contracts.clone();

    let mut operands = Ids::new();
    let mut other_body_units = Ids::new();
    let mut closed_repeats = 0;
    for (i, e) in graph.edges.iter().enumerate() {
        let inside = g.has(e.from);
        let target = g.has(e.to);
        if inside && target {
            internal.push(i);
            closed_repeats += usize::from(e.kind == "loop_carried");
        } else if inside != target {
            crossing.push(i);
            *types.entry(e.kind).or_default() += 1;
            if let Some(b) = e.binding {
                if inside {
                    outputs.insert(b);
                } else {
                    inputs.insert(b);
                }
            }
            if inside && matches!(d.units[e.to].kind, Kind::Send | Kind::StateWrite) {
                external_effects.insert(e.to);
            }
            if e.kind == "operand" && target {
                operands.insert(e.from);
            }
            if e.kind == "activation"
                && inside
                && !matches!(d.units[e.to].kind, Kind::Send | Kind::StateWrite)
            {
                other_body_units.insert(e.to);
            }
            match e.kind {
                "control" | "activation" => {
                    checks.insert("preserve_control");
                }
                "may_precede" => {
                    checks.insert("preserve_effect_order");
                }
                "operand" => {
                    checks.insert("pass_operand");
                }
                _ => {}
            }
        }
    }
    for u in &d.units {
        if u.reachability != "reachable" {
            continue;
        }
        if !g.has(u.id) {
            if !u.inputs.is_disjoint(&g.states) {
                external_reads.insert(u.id);
            }
            if !graph.writes[u.id].is_disjoint(&g.states) {
                external_writes.insert(u.id);
            }
            continue;
        }
        if !graph.writes[u.id].is_subset(&g.states) {
            foreign_writes.insert(u.id);
        }
        inputs.extend(u.entry_inputs.difference(&g.states).copied());
        if !u.observations.is_empty() {
            checks.insert("check_effects_and_dispatch");
        }
        if u.expressions.iter().any(|e| match m.arena.exprs[e.0].op {
            Op::IvarRead { .. } | Op::IvarWrite { .. } => true,
            Op::Call { site, .. } => {
                matches!(m.sites[site].receiver.as_deref(), None | Some("self"))
            }
            _ => false,
        }) {
            checks.insert(if u.kind == Kind::StateSeed {
                "pass_initial_value"
            } else {
                "original_receiver_dependency"
            });
        }
        contracts.extend(u.contract_roles.iter().map(|r| r.contract));
    }
    let evidence = contract_evidence(d, g, contracts, &mut checks);
    let closed =
        external_reads.is_empty() && external_writes.is_empty() && foreign_writes.is_empty();
    let (after_only, observations) = external_access(d, g, &external_reads);
    let state_use = if g.states.is_empty() {
        "none"
    } else if closed {
        "internal"
    } else if external_writes.is_empty()
        && foreign_writes.is_empty()
        && after_only == external_reads
    {
        checks.insert("consider_returning_loop_result");
        "after_loop_only"
    } else {
        checks.insert("resolve_state_boundary");
        "shared_or_unknown"
    };
    if !external_effects.is_empty() {
        checks.insert("retain_external_effects");
    }
    if !other_body_units.is_empty() {
        checks.insert("review_partial_loop");
    }
    if g.states
        .iter()
        .map(|&b| m.arena.bindings[b].owner.0)
        .collect::<Ids>()
        .len()
        > 1
    {
        checks.insert("different_state_lifetimes");
    }
    let access:Vec<_>=g.states.iter().map(|&b| {
        let scope=m.arena.bindings[b].owner;
        let initial:Vec<_>=g.contracts.iter().filter_map(|&id|{
            let c=&d.metadata["state_contracts"][id];
            (c["binding"]==b).then(||json!({"contract":id,"value":c["initial"],"loop_scope":c["scope"]}))
        }).collect();
        let writers:Vec<_>=g.members.keys().filter(|&&u|graph.writes[u].contains(&b)).collect();
        let readers:Vec<_>=g.members.keys().filter(|&&u|d.units[u].inputs.contains(&b)).collect();
        json!({"binding":b,"scope":scope,"initial":initial,"name":m.arena.bindings[b].name,"role":m.arena.bindings[b].role,"writers":writers,"readers":readers})
    }).collect();
    json!({"kind":g.form,"members":g.members.keys().collect::<Vec<_>>(),"reasons":g.members,
        "states":g.states,"access":access,"boundary":g.boundary,"contracts":evidence,
        "interface":{"inputs":inputs,"outputs":outputs,"operand_sources":operands,"external_effects":external_effects,"other_body_units":other_body_units},
        "state_boundary":{"usage":state_use,"observations":observations,"after_only_readers":after_only,"closed":closed,"external_readers":external_reads,"external_writers":external_writes,
            "other_state_writers":foreign_writes},
        "links":{"internal":internal,"crossing":crossing,"by_kind":types,"internal_repeats":closed_repeats},
        "review":checks})
}

pub fn discover(m: &Method, catalog: &Catalog, index: &Inventory) -> Value {
    let d = analyze(m, catalog);
    if d.metadata["status"] != "modeled" {
        return json!({"status":"lexical_only","limitation":d.metadata["limitation"],"candidates":[]});
    }
    let graph = Graph::new(m, &d);
    let groups = match graph.candidates() {
        Ok(groups) => groups,
        Err(reason) => {
            return json!({"status":"limited","limitation":{"reason":reason},"candidates":[]});
        }
    };
    let model = (!groups.is_empty()).then(|| simulation::Model::recognize(m, &d, index, None));
    let mut candidates = vec![];
    for (id, g) in groups.iter().enumerate() {
        let mut entry = describe(m, &graph, g);
        let contains: Vec<_> = groups
            .iter()
            .enumerate()
            .filter_map(|(i, other)| {
                (other.members.len() < g.members.len()
                    && other.states.is_subset(&g.states)
                    && other.members.keys().all(|&u| g.has(u)))
                .then_some(i)
            })
            .collect();
        entry["id"] = json!(id);
        entry["contains"] = json!(contains);
        if let Some(model) = &model {
            entry["simulation"] = evaluate(model, &d, g);
        }
        candidates.push(entry);
    }
    let units: Vec<_> = d
        .units
        .iter()
        .map(|u| {
            json!({"id":u.id,"kind":u.kind,"scope":u.scope,"lines":u.lines,
        "inputs":u.inputs,"outputs":u.outputs,"roots":u.roots})
        })
        .collect();
    json!({"status":"modeled","model":d.metadata["model"],"units":units,"edges":d.edges,
        "bindings":d.metadata["bindings"],"boundaries":d.boundaries,"state_contracts":d.metadata["state_contracts"],
        "stability_groups":d.metadata["stability_groups"],"lookup_truncated":d.metadata["lookup_truncated"],"state_paths":d.metadata["state_paths"],
        "candidates":candidates})
}
