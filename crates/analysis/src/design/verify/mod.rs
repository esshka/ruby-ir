//! Verify subtractions over a single scalar recurrence. Symbolic execution
//! uses the raw guards/operands; proposed min/max rewrites are never axioms.
mod encode;
mod proof;
use super::{
    Catalog, effects, invariants,
    ir::{Outcome, Report, Term, ValueId as V},
    simplify,
};
use encode::Encoder;
use ir_core::Method;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub type Model = BTreeMap<String, String>;
pub enum Answer {
    Sat(Model),
    Unsat,
    Unknown,
}
pub trait Solver {
    fn label(&mut self, _label: &str) {}
    fn load(&mut self, script: &str) -> std::result::Result<(), String>;
    fn check(&mut self, formula: &str, names: &[String]) -> std::result::Result<Answer, String>;
}
struct Error {
    reason: String,
    value: Option<V>,
}
impl Error {
    fn at(reason: &str, v: V) -> Self {
        Self {
            reason: reason.into(),
            value: Some(v),
        }
    }
}
impl From<String> for Error {
    fn from(reason: String) -> Self {
        Self {
            reason,
            value: None,
        }
    }
}
impl From<&str> for Error {
    fn from(s: &str) -> Self {
        s.to_string().into()
    }
}
type Result<T> = std::result::Result<T, Error>;

struct Path {
    guard: V,
    kind: &'static str,
    out: V,
    decrement: Option<V>,
}
struct Frame {
    before: V,
    paths: Vec<Path>,
}
struct Program<'a> {
    encoder: Encoder<'a>,
    frames: Vec<Frame>,
    stable: Vec<String>,
    inputs: Vec<(V, Option<V>)>,
}

fn frame(
    enc: &mut Encoder<'_>,
    d: &invariants::Discovery<'_>,
    before: V,
    outcomes: &[Outcome],
) -> Result<Frame> {
    if outcomes.len() != d.transitions.len() || outcomes.is_empty() {
        return Err("incomplete_transitions".into());
    }
    enc.int(before)?;
    let mut paths = vec![];
    for (o, t) in outcomes.iter().zip(&d.transitions) {
        if o.kind == "return" {
            return Err("nonlocal_return".into());
        }
        enc.boolean(o.guard)?;
        let out = o.values[0];
        enc.int(out)?;
        let decrement = match t.transformation {
            "unchanged" => None,
            "subtract" => {
                let mut id = out;
                while let Term::Assignment { input, .. } = enc.report.values[id.0].term {
                    id = input;
                }
                let Some(("-", _, right)) = simplify::binary(enc.report, id) else {
                    return Err(Error::at("preview_mismatch", id));
                };
                enc.int(right)?;
                Some(right)
            }
            _ => return Err("unsupported_update".into()),
        };
        paths.push(Path {
            guard: o.guard,
            kind: o.kind,
            out,
            decrement,
        });
    }
    Ok(Frame { before, paths })
}

fn compile<'a>(
    r: &'a Report<'a>,
    d: &invariants::Discovery<'_>,
    groups: &[effects::Group<'_>],
    used: &BTreeSet<usize>,
) -> Result<Program<'a>> {
    let l = &r.loops[0];
    let slot = &l.slots[0];
    let mut enc = Encoder::new(r);
    enc.int(slot.initial)?;
    let mut frames = vec![frame(&mut enc, d, slot.current, &l.outcomes)?];
    for step in &l.preview {
        if !l
            .outcomes
            .iter()
            .zip(&step.outcomes)
            .all(|(a, b)| a.node == b.node && a.kind == b.kind)
        {
            return Err("preview_outcome_mismatch".into());
        }
        frames.push(frame(&mut enc, d, step.inputs[0], &step.outcomes)?);
    }
    if frames.len() < 2 {
        return Err("missing_preview".into());
    }
    let mut stable = vec![];
    for &index in used {
        let group = &groups[index];
        if group.status != "conditional" {
            return Err("blocked_stability_group".into());
        }
        let expressions: BTreeSet<_> = group
            .values
            .iter()
            .map(|v| r.values[v.0].expr.unwrap().0)
            .collect();
        // Equalities are local to one activation. A skipped send has no result
        // to constrain, and the next element can have a different observation.
        for iteration in std::iter::once(None).chain(l.preview.iter().map(|s| Some(s.index))) {
            let observations: Vec<_> = r
                .events
                .iter()
                .filter(|e| {
                    e.iteration == iteration && e.kind == "call" && expressions.contains(&e.expr.0)
                })
                .collect();
            if observations.len() != group.values.len() || observations.len() > 16 {
                return Err("observation_budget".into());
            }
            for (i, a) in observations.iter().enumerate() {
                enc.int(a.value)?;
                enc.boolean(a.guard)?;
                for b in &observations[..i] {
                    stable.push(format!(
                        "(=> (and v{} v{}) (= v{} v{}))",
                        a.guard.0, b.guard.0, a.value.0, b.value.0
                    ));
                }
            }
        }
    }
    let guards: BTreeMap<_, _> = r
        .events
        .iter()
        .filter(|e| e.kind == "call")
        .map(|e| (e.value.0, e.guard))
        .collect();
    let mut inputs = vec![];
    let mut index = 0;
    while index < enc.inputs.len() {
        let v = enc.inputs[index];
        let guard = guards.get(&v.0).copied();
        if let Some(g) = guard {
            enc.boolean(g)?;
        }
        inputs.push((v, guard));
        index += 1;
    }
    Ok(Program {
        encoder: enc,
        frames,
        stable,
        inputs,
    })
}

pub fn verify(m: &Method, catalog: &Catalog, steps: u8, solver: &mut dyn Solver) -> Value {
    if !(1..=8).contains(&steps) {
        return json!({"status":"unknown","reason":"step_budget"});
    }
    let report = match crate::provenance(m, steps) {
        crate::Provenance::Unknown { limitation } => {
            return json!({"status":"unknown","limitation":limitation});
        }
        crate::Provenance::Modeled(report) => report,
    };
    let groups = effects::groups(m, &report, catalog);
    let simplified = simplify::simplify(&report, &groups);
    let discoveries = invariants::discover(&report, &simplified);
    let [d] = discoveries.as_slice() else {
        return json!({"status":"unknown","reason":"expected_one_carried_slot"});
    };
    if report.loops.len() != 1 || d.candidates.is_empty() {
        return json!({"status":"unknown","reason":"expected_single_subtractive_loop"});
    }
    let used: BTreeSet<_> = d
        .candidates
        .iter()
        .flat_map(|c| c.stability_groups.iter().copied())
        .collect();
    let result =
        compile(&report, d, &groups, &used).and_then(|program| proof::run(m, &program, d, solver));
    match result {
        Err(e) => json!({"status":"unknown","reason":e.reason,"value":e.value}),
        Ok(checks) => json!({"status":"checked","scope":d.scope,"binding":d.binding,
            "name":report.loops[0].slots[0].name,"steps":steps,"checks":checks,
            "model":{"arithmetic":"mathematical_integers","logic":"QF_LIA","iterator":report.model,
            "assumptions":["standard_numeric_dispatch","no_hidden_state_changes","normal_completion","arbitrary_finite_input"]},
            "stability_groups":groups,"assumed_groups_in_stable_profiles":used}),
    }
}
