//! Method-scale structural evidence. Counts refer to syntax, never runtime cost.
mod extract;
mod rank;

pub use extract::{Region, Variant, helper_name, regions, render};
use ir_core::{Method, Op, Role, ScopeKind};
pub use rank::{Ranking, rank};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Serialize, Default)]
pub struct Metrics {
    pub symbol: String,
    pub decisions: usize,
    pub block_decisions: usize,
    pub parameters: usize,
    pub input_read_sites: usize,
    pub input_selectors: BTreeSet<String>,
    pub class_dependencies: BTreeSet<String>,
    pub captured_writes: usize,
    pub state_write_sites: usize,
    pub calls: usize,
    pub opaque: usize,
    pub decision_lines: Vec<usize>,
    pub input_reads: Vec<Value>,
    pub write_lines: Vec<usize>,
}

pub fn measure(m: &Method) -> Metrics {
    let a = &m.arena;
    let mut v = Metrics {
        symbol: m.symbol.0.clone(),
        calls: m.sites.len(),
        parameters: a.scopes[0]
            .bindings
            .iter()
            .filter(|b| a.bindings[b.0].role == Role::Parameter)
            .count(),
        ..Metrics::default()
    };
    for (id, e) in a.exprs.iter().enumerate() {
        let decision = match &e.op {
            Op::Branch { .. } | Op::And { .. } | Op::Or { .. } => true,
            Op::Write { operator, .. } | Op::IvarWrite { operator, .. } => {
                matches!(operator.as_str(), "||=" | "&&=")
            }
            Op::Call { site, .. } => m.sites[*site].safe,
            _ => false,
        };
        if decision {
            v.decisions += 1;
            v.decision_lines.push(e.span.line);
            v.block_decisions += usize::from(a.scopes[e.scope.0].kind != ScopeKind::Method);
        }
        match &e.op {
            Op::Write { depth, .. } | Op::Target { depth, .. } if *depth > 0 => {
                v.captured_writes += 1;
                v.write_lines.push(e.span.line);
            }
            Op::IvarWrite { .. } | Op::Call { setter: true, .. } => v.state_write_sites += 1,
            Op::Opaque { .. } => v.opaque += 1,
            Op::Call {
                site,
                receiver: Some(r),
                args,
                block: None,
                ..
            } => {
                let message = &m.sites[*site].name;
                match &a.exprs[r.0].op {
                    Op::Literal { form, text } if form == "constant_read_node" => {
                        v.class_dependencies.insert(text.clone());
                    }
                    Op::Read { binding, .. }
                        if args.is_empty()
                            && matches!(
                                a.bindings[binding.0].role,
                                Role::Parameter | Role::It | Role::Numbered
                            ) =>
                    {
                        v.input_read_sites += 1;
                        v.input_selectors.insert(message.clone());
                        v.input_reads
                            .push(json!({"expr":id,"line":e.span.line,"binding":binding,
                            "receiver":a.bindings[binding.0].name,"selector":message}));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    v.decision_lines.sort();
    v
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
pub struct Costs {
    pub max_method_decisions: usize,
    pub total_decisions: usize,
    pub methods: usize,
    pub class_edges: usize,
    pub input_read_sites: usize,
    pub helper_parameters: usize,
    pub helper_input_read_sites: usize,
}
impl Costs {
    pub fn vector(&self) -> [usize; 7] {
        [
            self.max_method_decisions,
            self.total_decisions,
            self.methods,
            self.class_edges,
            self.input_read_sites,
            self.helper_parameters,
            self.helper_input_read_sites,
        ]
    }
    pub fn new(m: &Metrics, helper: Option<&Metrics>) -> Self {
        let empty = Metrics::default();
        let h = helper.unwrap_or(&empty);
        Self {
            max_method_decisions: m.decisions.max(h.decisions),
            total_decisions: m.decisions + h.decisions,
            methods: 1 + usize::from(helper.is_some()),
            class_edges: m.class_dependencies.len() + h.class_dependencies.len(),
            input_read_sites: m.input_read_sites + h.input_read_sites,
            helper_parameters: h.parameters,
            helper_input_read_sites: h.input_read_sites,
        }
    }
}

pub fn delta(before: &Method, after: &Method, helper: Option<&Method>) -> (Costs, Value) {
    let old = measure(before);
    let new = measure(after);
    let extracted = helper.map(measure);
    let base = Costs::new(&old, None);
    let costs = Costs::new(&new, extracted.as_ref());
    let shared: Vec<_> = extracted
        .as_ref()
        .into_iter()
        .flat_map(|h| h.input_selectors.intersection(&new.input_selectors))
        .collect();
    let introduced: Vec<_> = new
        .class_dependencies
        .difference(&old.class_dependencies)
        .collect();
    let diff = |a: usize, b: usize| b as i64 - a as i64;
    let result = json!({"shared_input_selectors":shared,"new_class_dependencies":introduced,"before":old,"caller":new,"helper":extracted,"costs":costs,"baseline_costs":base,
        "delta":{"caller_decisions":diff(old.decisions,new.decisions),
            "caller_block_decisions":diff(old.block_decisions,new.block_decisions),
            "total_decisions":diff(base.total_decisions,costs.total_decisions),
            "input_read_sites":diff(base.input_read_sites,costs.input_read_sites),
            "class_edges":diff(base.class_edges,costs.class_edges),
            "methods":diff(base.methods,costs.methods),
            "caller_captured_writes":diff(old.captured_writes,new.captured_writes)}});
    (costs, result)
}
