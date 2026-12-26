use super::super::{Discovery, Kind};
use crate::design::architecture::Region;
use ir_core::{Method, Op, Role};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Serialize)]
pub(super) struct Guard {
    pub unit: usize,
    pub inputs: BTreeSet<usize>,
    pub portable: bool,
    pub exit: &'static str,
}

#[derive(Serialize)]
pub(super) struct Allocation {
    pub state: usize,
    pub item: usize,
    pub amount: usize,
    pub value: usize,
    pub seed: Option<usize>,
    pub source: usize,
    pub iterator: usize,
    pub guards: Vec<Guard>,
    pub calculation: usize,
    pub send: usize,
    pub update: usize,
}

impl Allocation {
    pub fn recognize(m: &Method, d: &Discovery, r: &Region) -> Result<Self, &'static str> {
        let unique = |kind| {
            let mut ids = d.units.iter().filter(|u| u.kind == kind).map(|u| u.id);
            ids.next().filter(|_| ids.next().is_none())
        };
        let iterator = unique(Kind::Iteration).ok_or("expected_single_iteration")?;
        let source = unique(Kind::IterationSource).ok_or("expected_explicit_collection")?;
        let state = r.state.0;
        let seed = unique(Kind::StateSeed);
        let contract = &d.metadata["state_contracts"][0];
        if contract["binding"] != state
            || !contract["transitions"].as_array().is_some_and(|ts| {
                ts.iter().all(|t| match t["outcome"].as_str() {
                    Some("next" | "break") => t["result"] == contract["current"],
                    Some("normal") => {
                        t["transformation"] == "subtract" && t["decrement"] == r.merged.0
                    }
                    _ => false,
                })
            })
        {
            return Err("incomplete_state_contract");
        }
        if let Some(id) = seed {
            let u = &d.units[id];
            if id >= source
                || !u.contract_roles.iter().any(|role| role.role == "initial")
                || !matches!(&m.arena.exprs[u.roots[0].0].op,Op::Write{operator,..} if operator=="=")
            {
                return Err("unsupported_initializer");
            }
        } else if m.arena.bindings[state].role != Role::Parameter {
            return Err("unknown_initial_state");
        }
        let calculation = d
            .boundaries
            .iter()
            .find(|b| b.roots == [r.root] && b.output == r.output.0 && b.value == r.merged.0)
            .ok_or("missing_shared_boundary")?
            .unit;
        let steps = d.metadata["state_paths"][0]["shared_steps"]
            .as_array()
            .ok_or("missing_shared_step")?;
        let [step] = steps.as_slice() else {
            return Err("expected_single_shared_step");
        };
        let send = unique(Kind::Send).ok_or("expected_single_effect")?;
        let update = unique(Kind::CapturedUpdate).ok_or("expected_single_update")?;
        if step["producer"] != calculation
            || step["value"] != r.merged.0
            || step["sends"] != serde_json::json!([send])
            || step["update"] != update
            || d.units[update].roots != [r.update]
            || !d
                .edges
                .iter()
                .any(|e| e["kind"] == "may_precede" && e["from"] == send && e["to"] == update)
        {
            return Err("expected_effect_before_update");
        }
        let mut guards = vec![];
        for u in &d.units {
            if u.kind != Kind::SkipGuard && u.kind != Kind::StopGuard {
                continue;
            }
            let portable = u.expressions.iter().all(|e| match &m.arena.exprs[e.0].op {
                Op::Read { .. } => true,
                Op::Literal { text, .. } => text != "self",
                Op::Jump { args, .. } => args.is_empty(),
                Op::Branch { .. } | Op::And { .. } | Op::Or { .. } => true,
                Op::Call {
                    site,
                    receiver: Some(_),
                    block: None,
                    setter: false,
                    ..
                } => m.sites[*site].receiver.as_deref() != Some("self"),
                _ => false,
            }) && u.inputs.iter().all(|b| *b == r.item.0 || *b == state);
            guards.push(Guard {
                unit: u.id,
                inputs: u.inputs.clone(),
                portable,
                exit: if u.kind == Kind::SkipGuard {
                    "next"
                } else {
                    "break"
                },
            });
        }
        // Restrict the protocol to an entire each expression in tail position.
        // Nothing after the loop may observe a relocated slot.
        let mut order = Vec::from_iter(seed);
        order.extend([source, iterator]);
        order.extend(guards.iter().map(|g| g.unit));
        order.extend([calculation, send, update]);
        if !order.iter().copied().eq(0..d.units.len())
            || d.units.iter().any(|u| u.reachability != "reachable")
            || m.arena.scopes[0].body.last() != d.units[iterator].roots.first()
            || d.units[source].inputs.contains(&state)
            || d.units[send]
                .inputs
                .iter()
                .any(|b| *b != r.item.0 && *b != r.output.0)
            || d.units[send].has_barrier(m)
        {
            return Err("unsupported_allocation_context");
        }
        Ok(Self {
            state,
            item: r.item.0,
            amount: r.output.0,
            value: r.merged.0,
            seed,
            source,
            iterator,
            guards,
            calculation,
            send,
            update,
        })
    }
}
