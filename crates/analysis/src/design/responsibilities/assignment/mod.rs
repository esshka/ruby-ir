//! Compare one-unit relocations. No data from the working tree, no code generation.
mod candidates;
pub use candidates::Inventory;

use super::{Catalog, Discovery, Kind, Unit, analyze};
use ir_core::{Method, Op};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Keep,
    Receiver,
    CollectionClass,
    NewClass,
}

#[derive(Serialize)]
struct Host {
    id: String,
    owner: Option<String>,
    mode: Mode,
    binding: Option<usize>,
    evidence: Value,
    blockers: BTreeSet<&'static str>,
    #[serde(skip)]
    units: BTreeSet<usize>,
    #[serde(skip)]
    supported: BTreeSet<usize>,
}

#[derive(Serialize, PartialEq, Eq)]
struct Costs {
    decisions_left_in_caller: usize,
    explicit_arguments: usize,
    external_input_sends: usize,
    new_types: usize,
    decisions_in_existing_types: usize,
    crossing_neighbors: usize,
}
impl Costs {
    fn vector(&self) -> [usize; 6] {
        [
            self.decisions_left_in_caller,
            self.explicit_arguments,
            self.external_input_sends,
            self.new_types,
            self.decisions_in_existing_types,
            self.crossing_neighbors,
        ]
    }
    fn dominates(&self, other: &Self) -> bool {
        self != other
            && self
                .vector()
                .into_iter()
                .zip(other.vector())
                .all(|(x, y)| x <= y)
    }
}

#[derive(Serialize)]
struct Placement<'a> {
    candidate: &'a str,
    status: &'static str,
    blockers: BTreeSet<&'static str>,
    review: BTreeSet<&'static str>,
    arguments: Vec<usize>,
    localized_sends: Vec<usize>,
    costs: Option<Costs>,
    dominated_by: Vec<&'a str>,
}

#[derive(Default)]
struct Facts {
    blockers: BTreeSet<&'static str>,
    review: BTreeSet<&'static str>,
    decisions: usize,
    sends: BTreeMap<usize, usize>,
    neighbors: BTreeSet<usize>,
}

fn inspect(m: &Method, u: &Unit) -> Facts {
    let mut f = Facts::default();
    if u.reachability != "reachable" {
        f.blockers.insert("reachability_not_established");
    }
    if !matches!(u.kind, Kind::LocalValue | Kind::ValueChoice) || u.outputs.len() != 1 {
        f.blockers.insert("not_single_output_calculation");
    }
    if !u.observations.is_empty() {
        f.review.insert("check_effects_and_dispatch");
    }
    if !u.contract_roles.is_empty() {
        f.review.insert("preserve_state_contract");
    }
    for e in &u.expressions {
        let op = &m.arena.exprs[e.0].op;
        if let Some((binding, _)) = candidates::direct_send(m, e.0)
            && u.inputs.contains(&binding)
        {
            f.sends.insert(e.0, binding);
        }
        match op {
            Op::Call {
                site,
                block,
                setter,
                ..
            } => {
                let site = &m.sites[*site];
                f.decisions += usize::from(site.safe);
                if matches!(site.receiver.as_deref(), None | Some("self")) {
                    f.blockers.insert("requires_original_self");
                }
                if block.is_some() {
                    f.blockers.insert("block_protocol");
                }
                if *setter {
                    f.blockers.insert("state_write");
                }
            }
            Op::IvarRead { .. } | Op::IvarWrite { .. } => {
                f.blockers.insert("requires_original_self");
            }
            Op::Write { depth: 1.., .. } | Op::Target { depth: 1.., .. } => {
                f.blockers.insert("captured_write");
            }
            Op::Write {
                binding, operator, ..
            } if operator != "=" || !u.outputs.contains(&binding.0) => {
                f.blockers.insert("additional_local_state");
            }
            Op::Jump { .. } => {
                f.blockers.insert("nonlocal_exit");
            }
            Op::Branch { .. } | Op::And { .. } | Op::Or { .. } => {
                f.decisions += 1;
            }
            Op::Opaque { .. } | Op::Yield { .. } | Op::Block { .. } => {
                f.blockers.insert("unsupported_context");
            }
            Op::Literal { text, .. } if text == "self" => {
                f.blockers.insert("requires_original_self");
            }
            _ => {}
        }
    }
    f
}

fn facts(m: &Method, d: &Discovery) -> Vec<Facts> {
    let mut facts: Vec<_> = d.units.iter().map(|u| inspect(m, u)).collect();
    for e in &d.edges {
        let (Some(a), Some(b)) = (e["from"].as_u64(), e["to"].as_u64()) else {
            continue;
        };
        let (a, b) = (a as usize, b as usize);
        if a == b {
            continue;
        }
        facts[a].neighbors.insert(b);
        facts[b].neighbors.insert(a);
        match e["kind"].as_str() {
            Some("control" | "activation") => {
                facts[b].review.insert("preserve_guard_and_activation");
            }
            Some("loop_carried") => {
                facts[b].review.insert("preserve_iteration_value");
            }
            Some("operand") => {
                facts[b].blockers.insert("external_operand");
            }
            _ => {}
        }
    }
    facts
}

fn evaluate_host<'a>(host: &'a Host, u: &Unit, f: &Facts) -> Option<Placement<'a>> {
    let keep = host.mode == Mode::Keep;
    let new = host.mode == Mode::NewClass;
    let mut blockers = host.blockers.clone();
    let mut review = BTreeSet::new();
    let mut arguments = vec![];
    let mut localized_sends = vec![];
    if !keep {
        if let Some(binding) = host.binding {
            if !u.inputs.contains(&binding) {
                return None;
            }
            localized_sends = f
                .sends
                .iter()
                .filter(|(_, b)| **b == binding)
                .map(|(&e, _)| e)
                .collect();
            if !localized_sends.iter().any(|e| host.supported.contains(e)) {
                blockers.insert("no_local_receiver_evidence");
            }
            review.insert("confirm_receiver_type_and_visibility");
        } else if !host.units.contains(&u.id) {
            return None;
        }
        blockers.extend(&f.blockers);
        review.extend(&f.review);
        review.insert("behavior_unverified");
        if host.mode == Mode::CollectionClass {
            review.insert("confirm_collection_type_and_class_api");
        }
        if new {
            review.insert("check_constant_and_file_availability");
        }
        arguments.extend(
            u.inputs
                .iter()
                .copied()
                .filter(|&b| Some(b) != host.binding),
        );
    }
    let costs = blockers.is_empty().then(|| Costs {
        decisions_left_in_caller: if keep { f.decisions } else { 0 },
        explicit_arguments: arguments.len(),
        external_input_sends: f.sends.len() - localized_sends.len(),
        new_types: usize::from(new),
        decisions_in_existing_types: if new { 0 } else { f.decisions },
        crossing_neighbors: if keep { 0 } else { f.neighbors.len() },
    });
    let status = if keep {
        "baseline"
    } else if costs.is_some() {
        "review"
    } else {
        "blocked"
    };
    Some(Placement {
        candidate: &host.id,
        status,
        blockers,
        review,
        arguments,
        localized_sends,
        costs,
        dominated_by: vec![],
    })
}

fn compare(u: &Unit, f: &Facts, hosts: &[Host]) -> Value {
    let mut placements: Vec<_> = hosts
        .iter()
        .filter_map(|h| evaluate_host(h, u, f))
        .collect();
    let mut frontier = vec![];
    for i in 0..placements.len() {
        let Some(costs) = &placements[i].costs else {
            continue;
        };
        let better: Vec<_> = placements
            .iter()
            .filter(|p| p.costs.as_ref().is_some_and(|other| other.dominates(costs)))
            .map(|p| p.candidate)
            .collect();
        if better.is_empty() {
            frontier.push(placements[i].candidate);
        }
        placements[i].dominated_by = better;
    }
    json!({"unit":u.id,"kind":u.kind,"roots":u.roots,"lines":u.lines,"inputs":u.inputs,
        "outputs":u.outputs,"contract_roles":u.contract_roles,"neighbors":f.neighbors,
        "input_send_sites":f.sends.keys().collect::<Vec<_>>(),"move_blockers":f.blockers,
        "placements":placements,"frontier":frontier})
}

pub fn evaluate(m: &Method, catalog: &Catalog, index: &Inventory) -> Value {
    let d = analyze(m, catalog);
    if d.metadata["status"] != "modeled" {
        return json!({"status":"lexical_only","limitation":d.metadata["limitation"],
            "candidates":[],"units":[]});
    }
    let hosts = candidates::generate(m, &d, index);
    if hosts.len() > 64 {
        return json!({"status":"limited","limitation":{"reason":"candidate_budget","count":hosts.len(),"limit":64},
            "candidates":[],"units":[]});
    }
    let facts = facts(m, &d);
    let units: Vec<_> = d
        .units
        .iter()
        .zip(&facts)
        .map(|(u, f)| compare(u, f, &hosts))
        .collect();
    json!({"status":"modeled","model":d.metadata["model"],"scenario":"one_unit_at_a_time",
        "state_contracts":d.metadata["state_contracts"],"stability_groups":d.metadata["stability_groups"],
        "lookup_truncated":d.metadata["lookup_truncated"],"bindings":d.metadata["bindings"],"state_paths":d.metadata["state_paths"],
        "boundaries":d.boundaries,"candidates":hosts,"units":units})
}
