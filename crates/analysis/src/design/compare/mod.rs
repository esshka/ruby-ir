//! Relational execution of a single each-block before/after extraction.
mod execute;
mod relational;
mod safety;
use super::verify::{Answer, Model, Solver};
use execute::{Event, State};
use ir_core::{Method, Op, Role, ScopeId};
pub use safety::assess;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, String>;

fn scalar(model: &Model, name: &str) -> Value {
    match model[name].as_str() {
        "true" => json!(true),
        "false" => json!(false),
        text => text
            .parse::<i64>()
            .map_or_else(|_| json!(text), |n| json!(n)),
    }
}

struct Circuit {
    script: String,
    names: Vec<String>,
    reads: BTreeMap<(String, usize), String>,
    work: usize,
}
impl Circuit {
    fn new() -> Self {
        Self {
            script: "(set-logic QF_LIA)\n(declare-const balance Int)\n".into(),
            names: vec!["balance".into()],
            reads: BTreeMap::new(),
            work: 0,
        }
    }
    fn define(&mut self, sort: &str, expr: String) -> String {
        let name = format!("q{}", self.names.len());
        self.names.push(name.clone());
        self.script.push_str(&format!(
            "(declare-const {name} {sort})\n(assert (= {name} {expr}))\n"
        ));
        name
    }
    // Corresponding observations share a value by dynamic occurrence index.
    // Multiple calls of the same selector still receive independent values.
    fn observation(&mut self, name: &str, ordinal: usize) -> String {
        self.reads
            .entry((name.into(), ordinal))
            .or_insert_with(|| {
                let id = format!("r{}", self.names.len());
                self.script.push_str(&format!("(declare-const {id} Int)\n"));
                self.names.push(id.clone());
                id
            })
            .clone()
    }
}

// Compare the complete prefix and iterator receiver in postorder. The two
// trailing IDs (block and call) vary with the size of the replaced body.
fn prefix(m: &Method) -> Result<Value> {
    let a = &m.arena;
    if m.limitation.is_some() || a.scopes.len() != 2 || a.exprs.len() > 2048 {
        return Err("expected_one_supported_block".into());
    }
    let root = &a.scopes[0];
    let block = &a.scopes[1];
    let params = root
        .parameter_source
        .as_ref()
        .ok_or("reindex_for_parameter_metadata")?;
    let Some((last, body)) = root.body.split_last() else {
        return Err("empty_method".into());
    };
    let Op::Call {
        site,
        receiver: Some(recv),
        args,
        block: Some(b),
        setter: false,
    } = &a.exprs[last.0].op
    else {
        return Err("method_must_end_with_each".into());
    };
    if m.sites[*site].name != "each"
        || m.sites[*site].safe
        || !args.is_empty()
        || !matches!(a.exprs[b.0].op, Op::Block { child: ScopeId(1) })
    {
        return Err("unsupported_iterator".into());
    }
    let params_in_block: Vec<_> = block
        .bindings
        .iter()
        .map(|b| &a.bindings[b.0])
        .filter(|b| b.role == Role::Parameter)
        .collect();
    if params_in_block.len() != 1
        || block
            .parameter_source
            .as_deref()
            .map(|s| s.trim_matches('|').trim())
            != Some(params_in_block[0].name.as_str())
    {
        return Err("expected_single_item_parameter".into());
    }
    let mut ops = vec![];
    for (i, e) in a.exprs.iter().enumerate() {
        if e.scope != ScopeId(0) || i == last.0 || i == b.0 {
            continue;
        }
        if matches!(e.op, Op::Jump { .. } | Op::Yield { .. }) {
            return Err("unsupported_prefix_control".into());
        }
        let send = match e.op {
            Op::Call { site, .. } => Some((&m.sites[site].name, m.sites[site].safe)),
            _ => None,
        };
        ops.push(json!([e.op, send]));
    }
    let bindings: Vec<_> = root.bindings.iter().map(|b| &a.bindings[b.0]).collect();
    Ok(json!([params, bindings, body, recv, ops]))
}

fn carried(m: &Method) -> BTreeSet<usize> {
    m.arena
        .exprs
        .iter()
        .filter_map(|e| match e.op {
            Op::Write { binding, depth, .. } if depth > 0 => Some(binding.0),
            _ => None,
        })
        .collect()
}

fn run(
    before: &Method,
    after: &Method,
    helper: Option<&Method>,
    stable: Option<&str>,
    solver: &mut dyn Solver,
) -> Result<Value> {
    if prefix(before)? != prefix(after)? {
        return Err("signature_or_prefix_changed".into());
    }
    let slots = carried(before);
    if slots.len() != 1 || !carried(after).is_subset(&slots) {
        return Err("expected_one_carried_slot".into());
    }
    let slot = *slots.first().unwrap();
    if let Some(h) = helper
        && (h.limitation.is_some() || h.arena.scopes.len() != 1 || h.arena.exprs.len() > 256)
    {
        return Err("unsupported_helper".into());
    }
    let mut c = Circuit::new();
    let left = execute::paths(before, slot, None, &mut c)?;
    let right = execute::paths(after, slot, helper, &mut c)?;
    if left.len() * right.len() > 256 {
        return Err("pair_budget".into());
    }
    if let Some(name) = stable
        && !c.reads.keys().any(|(key, _)| key == name)
    {
        return Err("stable_read_not_found".into());
    }
    solver.load(&c.script)?;
    let strict = relational::profile(&c, &left, &right, slot, None, solver)?;
    let relaxed = stable
        .map(|s| relational::profile(&c, &left, &right, slot, Some(s), solver))
        .transpose()?;
    let verdict = if strict["status"] == "equivalent" {
        "equivalent_in_model"
    } else if relaxed
        .as_ref()
        .is_some_and(|p| p["status"] == "equivalent")
    {
        "conditional"
    } else if strict["status"] == "different" {
        "different"
    } else {
        "unknown"
    };
    Ok(
        json!({"status":verdict,"carried":before.arena.bindings[slot].name,"prefix":"same_ir",
        "path_count":{"before":left.len(),"after":right.len(),"pairs":left.len()*right.len()},
        "strict":strict,"stable":relaxed,
        "assumptions":["same_unmodified_dependencies","unique_static_helper_dispatch","no_effect_from_helper_dispatch",
          "synchronous_each","integer_arithmetic","arbitrary_incoming_state","no_exceptions","no_hidden_mutation"]}),
    )
}

pub fn compare(
    before: &Method,
    after: &Method,
    helper: Option<&Method>,
    stable: Option<&str>,
    solver: &mut dyn Solver,
) -> Value {
    run(before, after, helper, stable, solver)
        .unwrap_or_else(|reason| json!({"status":"unknown","reason":reason}))
}
