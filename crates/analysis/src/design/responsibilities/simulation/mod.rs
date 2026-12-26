//! Simulate ownership and interfaces for a guarded, single-slot allocation loop.
//! All identities refer to the input definition. No Ruby is executed or edited.
mod projection;
mod shape;

use super::{Catalog, Kind, analyze, assignment::Inventory};
use crate::design::architecture;
use ir_core::Method;
use serde::Serialize;
use serde_json::{Value, json};
use shape::Allocation;
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub target: Option<&'a str>,
    pub units: &'a [usize],
    pub state: Option<usize>,
}

#[derive(Serialize)]
struct Plan {
    name: &'static str,
    moved: BTreeSet<usize>,
    state: Option<usize>,
}

impl Plan {
    fn owns(&self, u: usize) -> bool {
        self.moved.contains(&u)
    }
}

fn alternatives(a: &Allocation, req: Request<'_>) -> Vec<Plan> {
    let mut state = BTreeSet::from([a.calculation, a.update]);
    state.extend(a.seed);
    state.extend(
        a.guards
            .iter()
            .filter(|g| g.inputs.contains(&a.state))
            .map(|g| g.unit),
    );
    let mut process = state.clone();
    process.insert(a.iterator);
    process.extend(a.guards.iter().map(|g| g.unit));
    let mut plans = vec![
        Plan {
            name: "keep",
            moved: BTreeSet::new(),
            state: None,
        },
        Plan {
            name: "stateless_calculation",
            moved: BTreeSet::from([a.calculation]),
            state: None,
        },
        Plan {
            name: "stateful_allocation",
            moved: state,
            state: Some(a.state),
        },
        Plan {
            name: "allocation_process",
            moved: process,
            state: Some(a.state),
        },
    ];
    if !req.units.is_empty() {
        plans.push(Plan {
            name: "custom",
            moved: req.units.iter().copied().collect(),
            state: req.state,
        });
    }
    plans
}

fn blockers(
    plan: &Plan,
    a: &Allocation,
    d: &super::Discovery,
    collision: bool,
) -> BTreeSet<&'static str> {
    let mut reasons = BTreeSet::new();
    if plan.name == "keep" {
        return reasons;
    }
    if collision {
        reasons.insert("indexed_owner_collision");
    }
    for &id in &plan.moved {
        match d.units.get(id) {
            None => {
                reasons.insert("unknown_unit");
            }
            Some(u) if u.kind == Kind::IterationSource => {
                reasons.insert("collection_belongs_to_caller");
            }
            Some(_) if id == a.send => {
                reasons.insert("effect_must_remain_on_caller");
            }
            _ => {}
        }
    }
    if let Some(b) = plan.state {
        if b != a.state {
            reasons.insert("unknown_state_binding");
        }
        if a.seed.is_some_and(|u| !plan.owns(u)) {
            reasons.insert("missing_initializer");
        }
        if !plan.owns(a.update) {
            reasons.insert("missing_state_writer");
        }
        if d.units
            .iter()
            .any(|u| u.inputs.contains(&a.state) && !plan.owns(u.id))
        {
            reasons.insert("state_reader_left_outside");
        }
    } else if plan.owns(a.update) || a.seed.is_some_and(|u| plan.owns(u)) {
        reasons.insert("state_move_required");
    }
    if plan.owns(a.iterator)
        && (plan.state.is_none()
            || !plan.owns(a.calculation)
            || a.guards.iter().any(|g| !plan.owns(g.unit)))
    {
        reasons.insert("incomplete_iteration_body");
    }
    for guard in &a.guards {
        if plan.owns(guard.unit) && !guard.portable {
            reasons.insert("unsupported_guard_context");
        }
    }
    reasons
}

fn skipped(reason: &str) -> Value {
    json!({"status":"unsupported","limitation":{"reason":reason},"scenarios":[]})
}

// Reuse the recognized model for custom groups without enumerating the presets.
pub(super) struct Model {
    allocation: Allocation,
    pub(super) target: String,
    collision: bool,
}
impl Model {
    pub(super) fn recognize(
        m: &Method,
        d: &super::Discovery,
        index: &Inventory,
        target: Option<&str>,
    ) -> Result<Self, &'static str> {
        let regions = architecture::regions(m)?;
        let [region] = regions.as_slice() else {
            return Err("ambiguous_allocation_region");
        };
        let allocation = Allocation::recognize(m, d, region)?;
        let target = match target {
            Some(t)
                if t.starts_with(|c: char| c.is_ascii_uppercase())
                    && t.bytes().all(|b| b.is_ascii_alphanumeric()) =>
            {
                t.to_owned()
            }
            Some(_) => return Err("invalid_target"),
            None => architecture::helper_name(m, None, region)?.0,
        };
        let collision = index.has_owner(&target);
        Ok(Self {
            allocation,
            target,
            collision,
        })
    }

    fn project(&self, d: &super::Discovery, plan: &Plan) -> Value {
        let reasons = blockers(plan, &self.allocation, d, self.collision);
        if reasons.is_empty() {
            projection::simulate(d, &self.allocation, plan)
        } else {
            json!({"plan":plan,"status":"blocked","blockers":reasons})
        }
    }

    fn report(&self, m: &Method, d: &super::Discovery, req: Request<'_>) -> Value {
        let scenarios: Vec<_> = alternatives(&self.allocation, req)
            .iter()
            .map(|plan| self.project(d, plan))
            .collect();
        let units: Vec<_> = d
            .units
            .iter()
            .map(|u| {
                json!({"id":u.id,"kind":u.kind,"lines":u.lines,"roots":u.roots,
            "inputs":u.inputs,"outputs":u.outputs,"contract_roles":u.contract_roles})
            })
            .collect();
        json!({"status":"modeled","model":d.metadata["model"],"source":m.symbol.0.split_once('#').map(|(owner,_)|owner),
            "target":self.target,"allocation":self.allocation,"units":units,"bindings":d.metadata["bindings"],"edges":d.edges,
            "contract":d.metadata["state_contracts"][0],"stability_groups":d.metadata["stability_groups"],
            "lookup_truncated":d.metadata["lookup_truncated"],"scenarios":scenarios})
    }

    pub(super) fn custom(
        &self,
        d: &super::Discovery,
        moved: BTreeSet<usize>,
        state: Option<usize>,
    ) -> Value {
        self.project(
            d,
            &Plan {
                name: "custom",
                moved,
                state,
            },
        )
    }
}

pub fn evaluate(m: &Method, catalog: &Catalog, index: &Inventory, req: Request<'_>) -> Value {
    let d = analyze(m, catalog);
    if d.metadata["status"] != "modeled" {
        return json!({"status":"lexical_only","limitation":d.metadata["limitation"],"scenarios":[]});
    }
    let model = match Model::recognize(m, &d, index, req.target) {
        Ok(model) => model,
        Err(reason) => return skipped(reason),
    };
    model.report(m, &d, req)
}
