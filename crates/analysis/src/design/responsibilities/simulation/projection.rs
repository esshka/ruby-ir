//! Project original constraints onto two owners, keeping split expressions explicit.
use super::super::Discovery;
use super::{Allocation, Plan};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Side {
    Caller,
    Target,
}

impl Plan {
    fn side(&self, id: usize) -> Side {
        if self.owns(id) {
            Side::Target
        } else {
            Side::Caller
        }
    }
}

#[derive(Serialize)]
struct Cut {
    internal: Vec<usize>,
    crossing: Vec<usize>,
    by_kind: BTreeMap<String, usize>,
    pairs: BTreeSet<(usize, usize)>,
    bindings: BTreeSet<usize>,
    carried: usize,
}

fn cut(d: &Discovery, a: &Allocation, p: &Plan) -> Cut {
    let mut c = Cut {
        internal: vec![],
        crossing: vec![],
        by_kind: BTreeMap::new(),
        pairs: BTreeSet::new(),
        bindings: BTreeSet::new(),
        carried: 0,
    };
    for (i, e) in d.edges.iter().enumerate() {
        let from = e["from"].as_u64().expect("edge source") as usize;
        let to = e["to"].as_u64().expect("edge destination") as usize;
        let kind = e["kind"].as_str().expect("edge kind");
        // A delegated predicate returns a Boolean. The actual jump and its
        // continuation stay with the loop. The return itself is a new port.
        let side = if kind == "control" && a.guards.iter().any(|g| g.unit == from) {
            p.side(a.iterator)
        } else {
            p.side(from)
        };
        if side == p.side(to) {
            c.internal.push(i);
        } else {
            c.crossing.push(i);
            c.pairs.insert((from, to));
            *c.by_kind.entry(kind.to_owned()).or_default() += 1;
            if let Some(binding) = e["binding"].as_u64() {
                c.bindings.insert(binding as usize);
            }
            c.carried += usize::from(kind == "loop_carried");
        }
    }
    c
}

#[derive(Serialize)]
struct Port {
    operation: &'static str,
    unit: usize,
    from: Side,
    to: Side,
    inputs: Vec<usize>,
    result: Option<usize>,
    protocol: &'static str,
}

fn interfaces(a: &Allocation, p: &Plan) -> Vec<Port> {
    let mut ports = vec![];
    let mut call = |operation, unit, inputs, result, protocol| {
        ports.push(Port {
            operation,
            unit,
            from: Side::Caller,
            to: Side::Target,
            inputs,
            result,
            protocol,
        })
    };
    if let Some(state) = p.state {
        call(
            "initialize",
            a.seed.unwrap_or(a.iterator),
            vec![state],
            None,
            "once_before_collection",
        );
    }
    if p.owns(a.iterator) {
        call(
            "iterate",
            a.iterator,
            vec![],
            None,
            "ordered_receiver_in_each_result_out",
        );
        ports.push(Port {
            operation: "yield_effect",
            unit: a.send,
            from: Side::Target,
            to: Side::Caller,
            inputs: vec![a.item, a.amount],
            result: None,
            protocol: "synchronous_before_commit",
        });
        return ports;
    }
    for g in &a.guards {
        if p.owns(g.unit) {
            call(
                "predicate",
                g.unit,
                g.inputs
                    .iter()
                    .copied()
                    .filter(|b| Some(*b) != p.state)
                    .collect(),
                None,
                "boolean_to_caller_jump",
            );
        }
    }
    if p.owns(a.calculation) {
        let mut args = vec![];
        if p.state.is_none() {
            args.push(a.state);
        }
        args.push(a.item);
        call(
            "calculate",
            a.calculation,
            args,
            Some(a.amount),
            "once_per_accepted_item",
        );
    }
    if p.owns(a.update) {
        call(
            "commit",
            a.update,
            vec![a.amount],
            None,
            "only_after_effect_success",
        );
    }
    ports
}

// Each cut def-use edge must be realizable by one of the proposed ports.
// A compute-return belongs to the *producer*. Arguments belong to the user.
// Several definitions may reach one read; keep their IDs as separate evidence.
fn route_data(d: &Discovery, p: &Plan, c: &Cut, ports: &[Port]) -> Result<Vec<Value>, usize> {
    let mut transfers = vec![];
    for &id in &c.crossing {
        let e = &d.edges[id];
        let Some(b) = e["binding"].as_u64().map(|v| v as usize) else {
            continue;
        };
        let from = e["from"].as_u64().ok_or(id)? as usize;
        let to = e["to"].as_u64().ok_or(id)? as usize;
        let route = ports.iter().enumerate().find_map(|(index, v)| {
            if v.unit == to && v.from == p.side(from) && v.to == p.side(to) && v.inputs.contains(&b)
            {
                Some((index, "argument"))
            } else if v.unit == from
                && v.to == p.side(from)
                && v.from == p.side(to)
                && v.result == Some(b)
            {
                Some((index, "return"))
            } else {
                None
            }
        });
        let (port, channel) = route.ok_or(id)?;
        transfers.push(
            json!({"edge":id,"interface":port,"channel":channel,"binding":b,"value":e["value"]}),
        );
    }
    Ok(transfers)
}

pub(super) fn simulate(d: &Discovery, a: &Allocation, p: &Plan) -> Value {
    let c = cut(d, a, p);
    let ports = interfaces(a, p);
    let transfers = match route_data(d, p, &c, &ports) {
        Ok(routes) => routes,
        Err(edge) => {
            return json!({"plan":p,"status":"blocked","blockers":["missing_value_route"],"edge":edge});
        }
    };
    // Follow one concrete symbol through the proposed protocol. The caller
    // may return the result to the target after the effect even though the
    // original calculation and update now belong to the same object.
    let amount_path:Vec<_>=ports.iter().enumerate().filter_map(|(i,v)|{
        if v.result==Some(a.amount) {
            Some(json!({"interface":i,"from":v.to,"to":v.from,"value":a.value,"channel":"return"}))
        }else if v.inputs.contains(&a.amount){
            Some(json!({"interface":i,"from":v.from,"to":v.to,"value":a.value,"channel":"argument"}))
        }else{None}
    }).collect();
    let state = p.side(a.update);
    let iteration = p.side(a.iterator);
    let mut order = vec![
        json!({"action":"read_initial","unit":a.seed,"owner":Side::Caller,"binding":a.state}),
        json!({"action":"store_initial","unit":a.seed,"owner":state,"binding":a.state}),
        json!({"action":"prepare_receiver","unit":a.source,"owner":Side::Caller}),
        json!({"action":"each","unit":a.iterator,"owner":iteration}),
    ];
    for g in &a.guards {
        order.push(json!({"action":"predicate","unit":g.unit,"owner":p.side(g.unit)}));
        order.push(
            json!({"action":g.exit,"unit":g.unit,"owner":iteration,"when":"original_branch_taken"}),
        );
    }
    order.extend([
        json!({"action":"calculate","owner":p.side(a.calculation),"unit":a.calculation,"value":a.value}),
        json!({"action":"effect","owner":Side::Caller,"unit":a.send,"value":a.value}),
        json!({"action":"commit","owner":state,"unit":a.update,"value":a.value,"when":"effect_succeeded"}),
    ]);
    let contract = &d.metadata["state_contracts"][0];
    let outcomes: Vec<_> = contract["transitions"]
        .as_array()
        .expect("modeled contract")
        .iter()
        .map(|t| {
            json!({"outcome":t["outcome"],"guard":t["guard"],"result":t["result"],"owner":state,
            "write":t["result"]!=contract["current"],"decrement":t["decrement"]})
        })
        .collect();
    let mut obligations = vec![];
    if !p.moved.is_empty() {
        if contract["gaps"].as_array().is_some_and(|g| !g.is_empty()) {
            obligations.push("review_contract_gaps");
        }
        obligations.extend([
            "check_new_constant_and_dispatch",
            "preserve_read_order_and_multiplicity",
            "preserve_guards_and_early_exits",
            "same_amount_for_effect_and_update",
        ]);
    }
    if p.state.is_some() {
        obligations.extend([
            "fresh_private_instance_per_invocation",
            "seed_once_before_collection",
            "commit_only_after_success",
            "no_write_on_next_or_break",
        ]);
    }
    if p.owns(a.iterator) {
        obligations.extend([
            "synchronous_callback_with_original_self",
            "propagate_exceptions",
            "forward_each_return_including_break",
        ]);
    }
    let caller: Vec<_> = d
        .units
        .iter()
        .filter(|u| !p.owns(u.id))
        .map(|u| u.id)
        .collect();
    let split: Vec<_> = a
        .guards
        .iter()
        .filter(|g| p.side(g.unit) != iteration)
        .map(|g| g.unit)
        .collect();
    let metrics = json!({"caller_units":caller.len(),"target_units":p.moved.len(),"split_guards":split.len(),
        "internal_edges":c.internal.len(),"crossing_edges":c.crossing.len(),"crossing_pairs":c.pairs.len(),
        "crossing_bindings":c.bindings.len(),"crossing_repeats":c.carried,"interfaces":ports.len(),
        "amount_transfers":amount_path.len(),"callbacks":ports.iter().filter(|v|v.from==Side::Target).count(),
        "caller_loop_branches":usize::from(!p.owns(a.calculation))+if iteration==Side::Caller {a.guards.len()}else{0}});
    json!({"plan":p,"status":if p.moved.is_empty(){"baseline"}else{"review"},
        "behavior":"unverified","caller":caller,"split_guards":split,"state":{
            "binding":a.state,"owner":state,"storage":if p.state.is_some(){"instance_field"}else{"caller_local"},
            "initial":contract["initial"],"current":contract["current"],"after":contract["after"],
            "readers":d.units.iter().filter(|u|u.inputs.contains(&a.state)).map(|u|u.id).collect::<Vec<_>>(),
            "writer":a.update,"outcomes":outcomes},
        "cut":c,"amount_path":amount_path,"transfers":transfers,"interfaces":ports,"schedule":order,"obligations":obligations,"metrics":metrics})
}
