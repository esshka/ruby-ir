//! Syntactic effects and evidence for comparing repeated observations.
//! Neither a selector match nor a single definition proves Ruby dispatch.
use super::ir::{Report, Term, ValueId};
use ir_core::{BindingId, ExprId, Method, Op, ScopeId};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub struct Observation {
    pub(super) expr: ExprId,
    line: usize,
    pub(super) kind: &'static str,
    name: String,
}
#[derive(Serialize)]
pub struct Summary {
    pub stability: &'static str,
    pub direct_state_write: bool,
    pub observations: Vec<Observation>,
    pub lexical_dependencies: Vec<String>,
    pub limitation: Option<String>,
}
#[derive(Serialize)]
pub struct Candidate {
    pub key: String,
    pub symbol: String,
    pub line: usize,
    pub summary: Summary,
}
#[derive(Default, Serialize)]
pub struct Catalog {
    pub candidates: BTreeMap<String, Vec<Candidate>>,
    pub truncated: bool,
    /// Indexed callees below the lookup depth. Their effects are not known.
    pub unresolved: BTreeSet<String>,
}

// A spelling is only a reason to withhold a rewrite, never proof of an effect.
fn volatile_hint(name: &str) -> bool {
    matches!(
        name,
        "rand"
            | "random_number"
            | "sample"
            | "shuffle"
            | "now"
            | "clock_gettime"
            | "uuid"
            | "gets"
            | "read"
            | "shift"
            | "pop"
            | "next"
    ) || name.ends_with('!')
}

// Forms such as `self.count += 1`, `@@total = 0` or `@a, @b = 1, 2`.
fn writes_state(prism_kind: &str) -> bool {
    (prism_kind.ends_with("_write_node") || prism_kind.ends_with("_target_node"))
        && !prism_kind.starts_with("local_variable_")
        && !matches!(
            prism_kind,
            "multi_write_node" | "multi_target_node" | "match_write_node"
        )
}

pub fn summarize(m: &Method) -> Summary {
    let mut observations = vec![];
    let mut direct_state_write = false;
    let mut unknown = false;
    let mut field_read = false;
    let mut volatile = false;
    let mut dependencies = BTreeSet::new();
    for (i, e) in m.arena.exprs.iter().enumerate() {
        let mut record = |kind, name: &str| {
            observations.push(Observation {
                expr: ExprId(i),
                line: e.span.line,
                kind,
                name: name.into(),
            })
        };
        match &e.op {
            Op::IvarWrite { name, operator, .. } => {
                if operator != "=" {
                    record("field_read", name);
                }
                record(
                    if matches!(operator.as_str(), "||=" | "&&=") {
                        "conditional_field_write"
                    } else {
                        "field_write"
                    },
                    name,
                );
                direct_state_write = true;
            }
            Op::IvarRead { name } => {
                record("field_read", name);
                field_read = true;
            }
            Op::Write {
                binding,
                depth,
                operator,
                ..
            } => {
                if *depth > 0 {
                    record("captured_write", &m.arena.bindings[binding.0].name);
                }
                if !matches!(operator.as_str(), "=" | "||=" | "&&=") {
                    record("operator_send", operator);
                    unknown = true;
                }
            }
            Op::Target { binding, depth } if *depth > 0 => {
                record("captured_write", &m.arena.bindings[binding.0].name);
            }
            Op::Call { site, setter, .. } => {
                let site = &m.sites[*site];
                if let Some(s) = crate::lexical_target(m, site) {
                    dependencies.insert(s.0);
                }
                if volatile_hint(&site.name) {
                    volatile = true;
                    record("volatile_selector_hint", &site.name);
                }
                if *setter {
                    direct_state_write = true;
                    record("setter_send", &site.name);
                } else {
                    record("dynamic_send", &site.name);
                }
                unknown = true;
            }
            Op::Opaque { prism_kind, .. } => {
                unknown = true;
                direct_state_write |= writes_state(prism_kind);
                record("opaque", prism_kind);
            }
            Op::Yield { .. } => {
                unknown = true;
                record("yield", "yield");
            }
            _ => {}
        }
    }
    let root = &m.arena.scopes[0];
    let stability = if direct_state_write {
        "write_observed"
    } else if volatile {
        "volatile_hint"
    } else if unknown {
        "unknown"
    } else if field_read {
        "state_dependent"
    } else if root.body.len() == 1
        && matches!(&m.arena.exprs[root.body[0].0].op,
            Op::Literal{form,..} if matches!(form.as_str(),"integer_node"|"true_node"|"false_node"|"nil_node"|"symbol_node"))
    {
        "literal_result"
    } else {
        "unestablished"
    };
    Summary {
        stability,
        direct_state_write,
        observations,
        lexical_dependencies: dependencies.into_iter().collect(),
        limitation: m.limitation.clone(),
    }
}

/// Only repeated no-argument observations need selector-based candidate lookup.
pub fn repeated_selectors(m: &Method) -> Vec<String> {
    let mut counts = BTreeMap::new();
    for e in &m.arena.exprs {
        if let Op::Call {
            site,
            args,
            block: None,
            setter: false,
            ..
        } = &e.op
            && args.is_empty()
        {
            *counts.entry(&m.sites[*site].name).or_insert(0) += 1;
        }
    }
    counts
        .into_iter()
        .filter(|(_, n)| *n > 1)
        .map(|(name, _)| name.clone())
        .collect()
}

#[derive(Serialize)]
pub struct Group<'a> {
    pub scope: ScopeId,
    pub receiver: Option<ValueId>,
    pub receiver_binding: Option<BindingId>,
    pub selector: &'a str,
    pub values: Vec<ValueId>,
    pub lines: Vec<usize>,
    pub status: &'static str,
    pub barriers: Vec<ExprId>,
    pub candidate_symbols: Vec<String>,
    pub blocking_symbols: Vec<String>,
    pub assumptions: Vec<&'static str>,
}

pub fn groups<'a>(m: &Method, r: &Report<'a>, catalog: &Catalog) -> Vec<Group<'a>> {
    let mut occurrences = BTreeMap::new();
    for (i, e) in r.events.iter().enumerate() {
        // Recurrence discovery uses only the template. Preview copies are
        // fresh activations, not repeated observations in that template.
        if e.iteration.is_some() || e.kind != "call" {
            continue;
        }
        let Term::Call {
            name,
            receiver,
            args,
            safe: false,
            block: None,
            setter: false,
        } = &r.values[e.value.0].term
        else {
            continue;
        };
        if !args.is_empty() {
            continue;
        }
        occurrences
            .entry((e.scope.0, receiver.map(|v| v.0), *name))
            .or_insert_with(Vec::new)
            .push(i);
    }
    let mut result = vec![];
    for ((scope, receiver, name), ids) in occurrences {
        if ids.len() < 2 {
            continue;
        }
        let receiver_binding = receiver.and_then(|i| match r.values[i].term {
            Term::Parameter { binding }
            | Term::Item { binding, .. }
            | Term::Assignment { binding, .. }
            | Term::Current { binding, .. } => Some(binding),
            _ => None,
        });
        let first = ids[0];
        let last = *ids.last().unwrap();
        let mut barriers = vec![];
        // Topological order alone cannot establish absence of interference.
        // Conservatively block other unresolved sends in the interval.
        for e in &r.events[first + 1..last] {
            if e.kind == "call"
                && let Term::Call {
                    name: other,
                    receiver: recv,
                    args,
                    block,
                    safe,
                    setter,
                } = &r.values[e.value.0].term
            {
                let same = *other == name
                    && recv.map(|v| v.0) == receiver
                    && args.is_empty()
                    && block.is_none()
                    && !setter
                    && !safe;
                let comparison = matches!(*other, "<" | "<=" | ">" | ">=" | "==" | "!=")
                    && args.len() == 1
                    && block.is_none();
                if !same && !comparison {
                    barriers.push(e.expr);
                }
            }
        }
        let start = m.arena.exprs[r.events[first].expr.0].span.start;
        let end = m.arena.exprs[r.events[last].expr.0].span.end;
        for (i, e) in m.arena.exprs.iter().enumerate() {
            if e.span.start >= start
                && e.span.start < end
                && (matches!(e.op, Op::IvarWrite { .. } | Op::Call { setter: true, .. })
                    || matches!(&e.op,Op::Write{operator,..} if !matches!(operator.as_str(),"="|"&&="|"||=")))
            {
                barriers.push(ExprId(i));
            }
        }
        barriers.sort_by_key(|id| id.0);
        barriers.dedup();
        let candidates: Vec<_> = catalog
            .candidates
            .iter()
            .filter(|(symbol, _)| {
                if receiver.is_none() {
                    let Op::Call { site, .. } = m.arena.exprs[r.events[first].expr.0].op else {
                        unreachable!()
                    };
                    crate::lexical_target(m, &m.sites[site]).is_some_and(|s| s.0 == **symbol)
                } else {
                    symbol.rsplit_once('#').is_some_and(|(_, s)| s == name)
                }
            })
            .collect();
        let mut writer = false;
        let mut volatile = volatile_hint(name);
        let mut incomplete = catalog.truncated;
        let mut blocking_symbols = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut pending: Vec<_> = candidates.iter().flat_map(|(_, defs)| *defs).collect();
        while let Some(hit) = pending.pop() {
            if !visited.insert(&hit.key) {
                continue;
            }
            if hit.summary.direct_state_write || hit.summary.stability == "volatile_hint" {
                blocking_symbols.insert(hit.symbol.clone());
                writer |= hit.summary.direct_state_write;
                volatile |= hit.summary.stability == "volatile_hint";
            }
            for dep in &hit.summary.lexical_dependencies {
                incomplete |= catalog.unresolved.contains(dep);
                pending.extend(catalog.candidates.get(dep).into_iter().flatten());
            }
        }
        let status = if writer {
            "candidate_write"
        } else if volatile {
            "volatile_hint"
        } else if !barriers.is_empty() {
            "interference"
        } else if incomplete {
            "incomplete_lookup"
        } else {
            "conditional"
        };
        result.push(Group {
            scope: ScopeId(scope),
            receiver: receiver.map(ValueId),
            receiver_binding,
            selector: name,
            values: ids.iter().map(|&i| r.events[i].value).collect(),
            lines: ids.iter().map(|&i| r.events[i].line).collect(),
            status,
            barriers,
            blocking_symbols: blocking_symbols.into_iter().collect(),
            candidate_symbols: candidates.into_iter().map(|(s, _)| s.clone()).collect(),
            assumptions: vec![
                "same_dispatch",
                "same_result_within_activation",
                "no_observable_effects",
                "no_intervening_mutation",
            ],
        });
    }
    result
}
