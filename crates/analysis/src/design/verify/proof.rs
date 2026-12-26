use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Law {
    Balance,
    Conservation,
    Bounds,
    Monotone,
    Nonnegative,
}
use Law::*;

impl Law {
    fn name(self) -> &'static str {
        match self {
            Balance => "step_balance",
            Conservation => "conservation",
            Bounds => "decrement_bounds",
            Monotone => "nonincreasing",
            Nonnegative => "nonnegative",
        }
    }
}

fn any(xs: Vec<String>) -> String {
    format!("(or {})", xs.join(" "))
}
fn amount(p: &Path) -> String {
    p.decrement.map_or("0".into(), |v| format!("v{}", v.0))
}

fn bad(frame: &Frame, law: Law) -> String {
    let before = format!("v{}", frame.before.0);
    let mut failures = vec![];
    for p in &frame.paths {
        let out = format!("v{}", p.out.0);
        let delta = amount(p);
        let good = match law {
            Balance => format!("(= (+ {out} {delta}) {before})"),
            Conservation => format!(
                "(=> (= (+ {before} accumulated) original) (= (+ {out} accumulated {delta}) original))"
            ),
            Bounds => format!("(and (<= 0 {delta}) (<= {delta} {before}))"),
            Monotone => format!("(<= {out} {before})"),
            Nonnegative => format!("(>= {out} 0)"),
        };
        failures.push(format!("(and v{} (not {good}))", p.guard.0));
    }
    any(failures)
}

fn bounded_failure(frames: &[Frame], law: Law) -> String {
    let last = frames.last().unwrap();
    if law != Conservation {
        return bad(last, law);
    }
    let initial = frames[0].before.0;
    let deltas = frames
        .iter()
        .flat_map(|frame| frame.paths.iter())
        .map(|p| format!("(ite v{} {} 0)", p.guard.0, amount(p)))
        .collect::<Vec<_>>()
        .join(" ");
    any(last
        .paths
        .iter()
        .map(|p| {
            format!(
                "(and v{} (distinct v{} (+ v{} {deltas})))",
                p.guard.0, initial, p.out.0
            )
        })
        .collect())
}

fn verdict(a: &Answer) -> &'static str {
    match a {
        Answer::Sat(_) => "sat",
        Answer::Unsat => "unsat",
        Answer::Unknown => "unknown",
    }
}

// Tighten only after the unbounded input query succeeds. Failure to shrink
// never changes the original verdict, and the returned model still satisfies goal.
fn compact(
    solver: &mut dyn Solver,
    program: &Program<'_>,
    goal: &str,
    names: &[String],
    original: Model,
) -> Result<Model> {
    for (low, high) in [("1", "2"), ("(- 1)", "1"), ("(- 10)", "10")] {
        let limits = program
            .inputs
            .iter()
            .filter(|(v, _)| program.encoder.is_integer(*v))
            .map(|(v, _)| format!("(<= {low} v{} {high})", v.0))
            .collect::<Vec<_>>()
            .join(" ");
        if let Answer::Sat(model) = solver.check(&format!("(and {goal} {limits})"), names)? {
            return Ok(model);
        }
    }
    Ok(original)
}

fn scalar(model: &Model, id: V) -> Result<Value> {
    let s = model.get(&format!("v{}", id.0)).ok_or("incomplete_model")?;
    Ok(match s.as_str() {
        "true" => json!(true),
        "false" => json!(false),
        _ => s.parse::<i64>().map_or_else(|_| json!(s), |i| json!(i)),
    })
}
fn trace(m: &Method, p: &Program<'_>, model: &Model, end: usize) -> Result<Value> {
    let mut steps = vec![];
    for (i, frame) in p.frames[1..=end].iter().enumerate() {
        let mut taken = vec![];
        for path in &frame.paths {
            if scalar(model, path.guard)? == true {
                taken.push(path);
            }
        }
        let [path] = taken.as_slice() else {
            return Err("ambiguous_witness_path".into());
        };
        if i + 1 < end && path.kind == "break" {
            return Err("invalid_witness_continuation".into());
        }
        let amount = match path.decrement {
            Some(v) => scalar(model, v)?,
            None => json!(0),
        };
        if let Some(prev) = steps.last() {
            let prev: &Value = prev;
            if prev["out"] != scalar(model, frame.before)? {
                return Err("invalid_witness_link".into());
            }
        }
        steps.push(
            json!({"iteration":i+1,"outcome":path.kind,"guard":path.guard,
            "before":scalar(model,frame.before)?,"out":scalar(model,path.out)?,"decrement":amount,
            "decrement_value":path.decrement,"result_value":path.out}),
        );
    }
    let mut inputs = vec![];
    for &(v, guard) in &p.inputs {
        let value = &p.encoder.report.values[v.0];
        if matches!(value.term, Term::Current { .. }) {
            continue;
        }
        if let Some(n) = value.iteration {
            if n as usize > end {
                continue;
            }
        } else if let Some(id) = value.expr
            && m.arena.exprs[id.0].scope.0 != 0
        {
            continue;
        } else if matches!(value.term, Term::Item { .. }) {
            continue;
        }
        if let Some(g) = guard
            && scalar(model, g)? != true
        {
            continue;
        }
        let label = match &value.term {
            Term::Parameter { binding } | Term::Item { binding, .. } => {
                m.arena.bindings[binding.0].name.as_str()
            }
            Term::Call { name, .. } | Term::Field { name } => name,
            _ => continue,
        };
        inputs.push(
            json!({"value":v,"iteration":value.iteration,"name":label,"expr":value.expr,
            "line":value.expr.map(|e|m.arena.exprs[e.0].span.line),"observed":scalar(model,v)?}),
        );
    }
    Ok(json!({"kind":"symbolic_model","inputs":inputs,"trace":steps}))
}

struct Profile {
    name: &'static str,
    nonnegative: bool,
    stable: bool,
}

fn check_profile(
    m: &Method,
    p: &Program<'_>,
    profile: &Profile,
    solver: &mut dyn Solver,
) -> Result<Vec<Value>> {
    let stable = if profile.stable && !p.stable.is_empty() {
        format!("(and {})", p.stable.join(" "))
    } else {
        "true".into()
    };
    let initial = p.frames[1].before.0;
    let current = p.frames[0].before.0;
    let start = if profile.nonnegative {
        format!("(>= v{initial} 0)")
    } else {
        "true".into()
    };
    let prefix = format!("(and {start} {stable})");
    // Exclude inconsistent preconditions, and require a reachable activation.
    let reachable = any(p.frames[1]
        .paths
        .iter()
        .map(|o| format!("v{}", o.guard.0))
        .collect());
    solver.label(profile.name);
    let feasible = solver.check(&format!("(and {prefix} {reachable})"), &[])?;
    if !matches!(feasible, Answer::Sat(_)) {
        let reason = if matches!(feasible, Answer::Unsat) {
            "infeasible_entry"
        } else {
            "solver_unknown"
        };
        return Ok(vec![
            json!({"profile":profile.name,"status":"unknown","reason":reason});
            5
        ]);
    }
    // Nonnegativity may be used as an induction hypothesis only after both
    // initialization and preservation have been discharged in this profile.
    let base = solver.check(&format!("(and {prefix} (< v{initial} 0))"), &[])?;
    let preservation = solver.check(
        &format!(
            "(and {stable} (>= v{current} 0) {})",
            bad(&p.frames[0], Nonnegative)
        ),
        &[],
    )?;
    let inductive = matches!(base, Answer::Unsat) && matches!(preservation, Answer::Unsat);
    let hypothesis = if inductive {
        format!("(>= v{current} 0)")
    } else {
        "true".into()
    };
    let names = p.encoder.names();
    let mut results = vec![];
    for law in [Balance, Conservation, Bounds, Monotone, Nonnegative] {
        solver.label(law.name());
        let negated = bad(&p.frames[0], law);
        let formula = if law == Conservation {
            // Initially accumulated=0 and original=initial, including the empty case.
            format!(
                "(or (distinct (+ v{initial} 0) v{initial}) (and {stable} {hypothesis} {negated}))"
            )
        } else {
            format!("(and {stable} {hypothesis} {negated})")
        };
        let step = solver.check(&formula, &[])?;
        let mut entry = json!({"profile":profile.name,"status":"unknown","nonnegative_inductive":inductive,
            "negative_initial":verdict(&base),"negative_successor_from_nonnegative":verdict(&preservation),
            "step_negation":verdict(&step)});
        if matches!(step, Answer::Unsat) {
            entry["status"] = json!("proven");
            entry["proof"] = json!(if law == Conservation {
                "zero_sum_base_and_accumulator_induction"
            } else {
                "all_transitions"
            });
        } else {
            // A satisfiable abstract transition can start in an unreachable
            // state. Only a model from the concrete initialization is a witness.
            entry["reason"] = json!("inconclusive_within_bound");
            for i in 1..p.frames.len() {
                let goal = format!("(and {prefix} {})", bounded_failure(&p.frames[1..=i], law));
                match solver.check(&goal, &names)? {
                    Answer::Sat(model) => {
                        let model = compact(solver, p, &goal, &names, model)?;
                        entry["counterexample"] = trace(m, p, &model, i)?;
                        entry["status"] = json!("violated");
                        entry.as_object_mut().unwrap().remove("reason");
                        break;
                    }
                    Answer::Unsat => {}
                    Answer::Unknown => {
                        entry["reason"] = json!("solver_unknown");
                        break;
                    }
                }
            }
        }
        results.push(entry);
    }
    Ok(results)
}

pub(super) fn run(
    m: &Method,
    p: &Program<'_>,
    d: &invariants::Discovery<'_>,
    solver: &mut dyn Solver,
) -> Result<Vec<Value>> {
    solver.load(&p.encoder.script)?;
    let mut profiles = vec![
        Profile {
            name: "open",
            stable: false,
            nonnegative: false,
        },
        Profile {
            name: "nonnegative_initial",
            stable: false,
            nonnegative: true,
        },
    ];
    if !p.stable.is_empty() {
        profiles.push(Profile {
            name: "stable_reads",
            stable: true,
            nonnegative: false,
        });
        profiles.push(Profile {
            name: "contract",
            stable: true,
            nonnegative: true,
        });
    }
    let mut rows = vec![];
    for profile in &profiles {
        rows.push(check_profile(m, p, profile, solver)?);
    }
    let mut out = vec![];
    for (i, law) in [Balance, Conservation, Bounds, Monotone, Nonnegative]
        .iter()
        .enumerate()
    {
        let cases: Vec<_> = rows.iter().map(|r| &r[i]).collect();
        let status = if cases[0]["status"] == "proven" {
            "proven"
        } else if cases.iter().any(|c| c["status"] == "proven") {
            "conditional"
        } else if cases.last().unwrap()["status"] == "violated" {
            "violated"
        } else {
            "unknown"
        };
        out.push(json!({"law":law.name(),"status":status,"discovered":d.candidates.iter().any(|c|c.law==law.name()),"profiles":cases}));
    }
    Ok(out)
}
