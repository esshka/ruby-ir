//! Realizations are alternative Ruby programs for one recognized pattern.
//! Only measured, re-parsed programs enter the structural comparison.
mod check;
pub mod equivalence;
pub use check::preserves_protocol;
mod recognize;
mod render;
use crate::design::architecture;
use ir_core::{Method, Op};
pub use recognize::{Plan, Side, plain, recognize};
pub use render::{Fragment, STRATEGIES, Strategy, Variant};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Serialize, Default, PartialEq, Eq)]
pub struct Costs {
    pub entry_decisions: usize,
    total_decisions: usize,
    definitions: usize,
    introduced_constants: usize,
    helper_parameters: usize,
    captured_slots: usize,
    yield_sites: usize,
    calls: usize,
}

impl Costs {
    pub fn measure(methods: &[&Method], constants: usize) -> Self {
        let mut costs = Self {
            definitions: methods.len(),
            introduced_constants: constants,
            ..Self::default()
        };
        for (i, m) in methods.iter().enumerate() {
            let metric = architecture::measure(m);
            costs.calls += metric.calls;
            costs.total_decisions += metric.decisions;
            if i < 2 {
                costs.entry_decisions += metric.decisions;
            } else {
                costs.helper_parameters += metric.parameters;
            }
            let mut slots = BTreeSet::new();
            for e in &m.arena.exprs {
                if let Some((b, 1..)) = e.op.local() {
                    slots.insert(b.0);
                }
                if matches!(e.op, Op::Yield { .. }) {
                    costs.yield_sites += 1;
                }
            }
            costs.captured_slots += slots.len();
        }
        costs
    }
    fn vector(&self) -> [usize; 8] {
        [
            self.entry_decisions,
            self.total_decisions,
            self.definitions,
            self.introduced_constants,
            self.helper_parameters,
            self.captured_slots,
            self.yield_sites,
            self.calls,
        ]
    }
    pub fn delta(&self, base: &Self) -> Value {
        let old = json!(base);
        let mut diff = json!(self);
        for (key, v) in diff.as_object_mut().expect("cost fields") {
            *v = json!(v.as_i64().unwrap() - old[key].as_i64().unwrap());
        }
        diff
    }
    fn dominates(&self, other: &Self) -> bool {
        self != other
            && self
                .vector()
                .into_iter()
                .zip(other.vector())
                .all(|(a, b)| a <= b)
    }
}

pub fn comparison(entries: &[(&str, Costs)]) -> Value {
    let mut front = vec![];
    let mut relations = vec![];
    for (name, costs) in entries {
        let better: Vec<_> = entries
            .iter()
            .filter(|(_, c)| c.dominates(costs))
            .map(|(n, _)| n)
            .collect();
        if better.is_empty() {
            front.push(name);
        }
        relations.push(json!({"strategy":name,"dominated_by":better}));
    }
    json!({"frontier":front,"comparisons":relations,"scope":"structural_review_only"})
}
