//! Discover candidate laws of guarded, subtractive loop transitions.
//! No execution, theorem proving, or inference of runtime Ruby types.
use super::ir::{Report, Term, ValueId as V};
use super::simplify::{Simplified, binary, integer};
use ir_core::{BindingId, ScopeId};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub struct Discovery<'a> {
    pub(super) scope: ScopeId,
    pub(super) binding: BindingId,
    name: &'a str,
    pub(super) initial: V,
    pub(super) current: V,
    after: V,
    pub(super) transitions: Vec<Transition>,
    pub(super) candidates: Vec<Candidate>,
    gaps: Vec<&'static str>,
}
#[derive(Serialize)]
pub(super) struct Transition {
    outcome: &'static str,
    pub(super) guard: V,
    pub(super) result: V,
    pub(super) transformation: &'static str,
    pub(super) decrement: Option<V>,
    pub(super) bound_witness: Option<V>,
    pub(super) uses: Vec<Use>,
}
#[derive(Serialize)]
pub(super) struct Use {
    pub(super) call: V,
    line: usize,
    pub(super) guard: V,
}
#[derive(Serialize)]
pub(super) struct Candidate {
    pub(super) law: &'static str,
    relation: &'static str,
    status: &'static str,
    requires: Vec<&'static str>,
    pub(super) stability_groups: Vec<usize>,
}

fn candidate(
    law: &'static str,
    relation: &'static str,
    bounds: Option<&BTreeSet<usize>>,
) -> Candidate {
    let mut requires = vec![
        "synchronous_iteration",
        "exact_ordered_numbers",
        "standard_numeric_dispatch",
        "no_hidden_state_changes",
        "normal_completion",
    ];
    if bounds.is_some() {
        requires.push("initial_nonnegative");
    }
    Candidate {
        law,
        relation,
        status: "conditional_candidate",
        requires,
        stability_groups: bounds.into_iter().flatten().copied().collect(),
    }
}

// Only conjunctions are unconditionally known on this path. An arbitrary
// disjunction must never be treated as proof of either alternative.
fn nonnegative(
    r: &Report<'_>,
    s: &Simplified,
    guard: V,
    operand: V,
    groups: &mut BTreeSet<usize>,
) -> Option<V> {
    if integer(r, s.root(operand)).is_some_and(|n| n >= 0) {
        return Some(s.root(operand));
    }
    let mut pending = vec![guard];
    let mut seen = BTreeSet::new();
    while let Some(v) = pending.pop() {
        let v = s.root(v);
        if !seen.insert(v.0) {
            continue;
        }
        match r.values[v.0].term {
            Term::All { left, right } => pending.extend([left, right]),
            Term::Test { value, truthy } => {
                let Some((op, l, h)) = binary(r, s.root(value)) else {
                    continue;
                };
                let positive = match (op, truthy) {
                    (">" | ">=", true) | ("<" | "<=", false) => (l, h),
                    ("<" | "<=", true) | (">" | ">=", false) => (h, l),
                    _ => continue,
                };
                if integer(r, s.root(positive.1)) == Some(0) && s.same(positive.0, operand, groups)
                {
                    return Some(v);
                }
            }
            _ => {}
        }
    }
    None
}

// A use is evidence of a shared local value, not evidence of persistence.
fn uses(r: &Report<'_>, value: V) -> Vec<Use> {
    let mut uses = vec![];
    for e in r.events.iter().filter(|e| e.kind == "call") {
        let Term::Call { args, .. } = &r.values[e.value.0].term else {
            continue;
        };
        let mut pending = args.clone();
        while let Some(arg) = pending.pop() {
            if arg == value {
                uses.push(Use {
                    call: e.value,
                    line: e.line,
                    guard: e.guard,
                });
                break;
            }
            if let Term::Group { items, .. } = &r.values[arg.0].term {
                pending.extend(items);
            }
        }
    }
    uses
}

pub fn discover<'a>(r: &Report<'a>, s: &Simplified) -> Vec<Discovery<'a>> {
    let minima: BTreeMap<_, _> = s
        .rewrites
        .iter()
        .filter(|w| w.rule == "min")
        .map(|w| (w.source.0, w))
        .collect();
    let mut out = vec![];
    for l in &r.loops {
        for (i, slot) in l.slots.iter().enumerate() {
            let mut d = Discovery {
                scope: l.scope,
                binding: slot.binding,
                name: slot.name,
                initial: slot.initial,
                current: slot.current,
                after: slot.after,
                transitions: vec![],
                candidates: vec![],
                gaps: vec![],
            };
            let mut subtract = false;
            let mut supported = true;
            let mut bounded = true;
            let mut groups = BTreeSet::new();
            for o in &l.outcomes {
                let result = o.values[i];
                let v = s.root(result);
                let mut transition = Transition {
                    outcome: o.kind,
                    guard: o.guard,
                    result,
                    transformation: "unchanged",
                    decrement: None,
                    bound_witness: None,
                    uses: vec![],
                };
                if v != slot.current {
                    if let Some(("-", left, right)) = binary(r, v)
                        && s.root(left) == slot.current
                    {
                        subtract = true;
                        transition.transformation = "subtract";
                        transition.decrement = Some(right);
                        transition.uses = uses(r, right);
                        let amount = s.root(right);
                        if amount == slot.current {
                            transition.bound_witness = Some(slot.current);
                        } else if let Some(min) = minima.get(&amount.0)
                            && min.operands.contains(&slot.current)
                        {
                            let other = if min.operands[0] == slot.current {
                                min.operands[1]
                            } else {
                                min.operands[0]
                            };
                            groups.extend(min.stability_groups.iter().copied());
                            transition.bound_witness =
                                nonnegative(r, s, o.guard, other, &mut groups);
                        }
                        bounded &= transition.bound_witness.is_some();
                    } else {
                        supported = false;
                        transition.transformation = "unsupported";
                    }
                }
                d.transitions.push(transition);
            }
            if !supported || !subtract {
                d.gaps.push("not_a_uniform_subtractive_recurrence");
            } else {
                d.candidates
                    .push(candidate("step_balance", "out + decrement = current", None));
                d.candidates.push(candidate(
                    "conservation",
                    "after + sum(decrements) = initial",
                    None,
                ));
                if bounded {
                    d.candidates.push(candidate(
                        "decrement_bounds",
                        "0 <= decrement <= current",
                        Some(&groups),
                    ));
                    d.candidates
                        .push(candidate("nonincreasing", "out <= current", Some(&groups)));
                    d.candidates
                        .push(candidate("nonnegative", "out >= 0", Some(&groups)));
                } else {
                    d.gaps.push("decrement_bounds_not_established");
                }
            }
            out.push(d)
        }
    }
    out
}
