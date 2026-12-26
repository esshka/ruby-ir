use super::*;

fn combine(op: &str, xs: &[String], empty: &str) -> String {
    if xs.is_empty() {
        empty.into()
    } else {
        format!("({op} {})", xs.join(" "))
    }
}

fn trace_diff(a: &State, b: &State, ignore: impl Fn(&Event) -> bool) -> String {
    let mut left = a.trace.iter().filter(|e| !ignore(e));
    let mut right = b.trace.iter().filter(|e| !ignore(e));
    let mut differences = vec![];
    loop {
        match (left.next(), right.next()) {
            (None, None) => break,
            (Some(x), Some(y))
                if x.kind == y.kind
                    && x.selector == y.selector
                    && x.arguments.len() == y.arguments.len() =>
            {
                for (u, v) in x.arguments.iter().zip(&y.arguments) {
                    u.differences(v, &mut differences);
                }
            }
            _ => return "true".into(),
        }
    }
    combine("or", &differences, "false")
}

fn witness(c: &Circuit, formula: &str, model: Model, solver: &mut dyn Solver) -> Result<Model> {
    // Only shrink a SAT model. Never restrict the domain of the proof.
    for (low, high) in [("1", "3"), ("(- 2)", "2")] {
        let bounds = std::iter::once("balance")
            .chain(c.reads.values().map(String::as_str))
            .map(|n| format!("(<= {low} {n} {high})"))
            .collect::<Vec<_>>()
            .join(" ");
        if let Answer::Sat(small) = solver.check(&format!("(and {bounds} {formula})"), &c.names)? {
            return Ok(small);
        }
    }
    Ok(model)
}

pub(super) fn profile(
    c: &Circuit,
    left: &[State],
    right: &[State],
    slot: usize,
    stable: Option<&str>,
    solver: &mut dyn Solver,
) -> Result<Value> {
    solver.label(if stable.is_some() {
        "stable_item_read"
    } else {
        "ordered_observations"
    });
    let mut equality = vec![];
    if let Some(name) = stable {
        let ids: Vec<_> = c
            .reads
            .iter()
            .filter(|((n, _), _)| n == name)
            .map(|(_, v)| v.as_str())
            .collect();
        if ids.len() > 1 {
            equality.push(format!("(= {})", ids.join(" ")))
        }
    }
    let assumption = combine("and", &equality, "true");
    let mut differences: [Vec<String>; 4] = Default::default();
    for a in left {
        for b in right {
            let guard = format!(
                "(and {} {})",
                combine("and", &a.guards, "true"),
                combine("and", &b.guards, "true")
            );
            let diff = [
                (a.outcome != b.outcome).to_string(),
                format!("(distinct {} {})", a.after(slot)?, b.after(slot)?),
                trace_diff(a, b, |e| e.kind == "read"),
                trace_diff(a, b, |e| {
                    e.kind == "read" && Some(e.selector.as_str()) == stable
                }),
            ];
            for (checks, condition) in differences.iter_mut().zip(diff) {
                checks.push(format!("(and {guard} {condition})"));
            }
        }
    }
    let mut checks = serde_json::Map::new();
    let mut status = "equivalent";
    let mut counterexample = Value::Null;
    for (key, ds) in [
        "control",
        "carried_value",
        "effects_and_writes",
        "ordered_trace",
    ]
    .into_iter()
    .zip(differences)
    {
        solver.label(key);
        let formula = format!("(and {assumption} {})", combine("or", &ds, "false"));
        let answer = solver.check(&formula, &c.names)?;
        let result = match answer {
            Answer::Unsat => "equivalent",
            Answer::Unknown => {
                if status != "different" {
                    status = "unknown"
                }
                "unknown"
            }
            Answer::Sat(model) => {
                if counterexample.is_null() {
                    let model = witness(c, &formula, model, solver)?;
                    let pick = |states: &[State]| -> Result<usize> {
                        let matches = states
                            .iter()
                            .enumerate()
                            .filter(|(_, p)| p.guards.iter().all(|g| model[g] == "true"))
                            .map(|(i, _)| i)
                            .collect::<Vec<_>>();
                        if matches.len() == 1 {
                            Ok(matches[0])
                        } else {
                            Err("ambiguous_witness_path".into())
                        }
                    };
                    let (i, j) = (pick(left)?, pick(right)?);
                    counterexample = json!({"check":key,"incoming":scalar(&model,"balance"),
                        "before":left[i].render(slot,&model)?,"after":right[j].render(slot,&model)?});
                }
                status = "different";
                "different"
            }
        };
        checks.insert(key.into(), json!(result));
    }
    Ok(
        json!({"status":status,"stable_read":stable,"checks":checks,"counterexample":counterexample}),
    )
}
