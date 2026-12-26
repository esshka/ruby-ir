//! Bounded relational execution of an original pair and its re-parsed realization.
mod execute;

use ir_core::{Method, digest};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Profile {
    Owned,
    Borrowed,
}

#[derive(Clone, Copy, Serialize)]
struct Input {
    rows: usize,
    start: i64,
    width: usize,
    fault: &'static str,
}

fn inputs() -> impl Iterator<Item = Input> {
    (0..=3)
        .flat_map(|rows| {
            (-1..=4).flat_map(move |start| {
                [1, 0, 2].map(|width| Input {
                    rows,
                    start,
                    width,
                    fault: "none",
                })
            })
        })
        .chain(
            ["load", "read", "after_cell", "release", "read_and_release"].map(|fault| Input {
                rows: 2,
                start: 1,
                width: 2,
                fault,
            }),
        )
}

#[derive(Serialize)]
struct Observation {
    path: Vec<&'static str>,
    events: Vec<Value>,
    outcome: Value,
    late: bool,
    origin: Value,
    access: Value,
}

impl Observation {
    // Ignore source addresses in the relation and cross-runtime fingerprint.
    fn record(&self, input: Input) -> Value {
        json!([
            [input.rows, input.start, input.width, input.fault],
            self.events,
            self.outcome,
            self.late
        ])
    }
}

fn compare_profile(
    original: &Method,
    generated: &[&Method],
    loader: &str,
    profile: Profile,
) -> Result<Value, &'static str> {
    let mut baseline = vec![];
    let mut candidate = vec![];
    let mut witnesses = json!({});
    let mut differences = 0;
    let mut effects = 0;
    let mut outcomes = 0;
    let mut late_reads = 0;
    let mut path = Value::Null;
    for input in inputs() {
        let symbol = &original.symbol.0;
        let a = execute::run(&[original], symbol, loader, input, profile)?;
        let b = execute::run(generated, symbol, loader, input, profile)?;
        if a.late {
            return Err("source_outside_lifetime");
        }
        if path.is_null() && !b.access.is_null() {
            path = json!({"source":b.origin,"consumer":b.access,"after_release":b.late,"steps":b.path,"original_steps":a.path});
        }
        let order = a.events != b.events;
        let outcome = a.outcome != b.outcome;
        effects += usize::from(order);
        outcomes += usize::from(outcome);
        late_reads += usize::from(b.late);
        if order || outcome || (b.late && profile == Profile::Borrowed) {
            differences += 1;
            let category = if input.fault == "read_and_release" {
                "cleanup"
            } else if input.fault != "none" {
                "exception"
            } else if outcome {
                "outcome"
            } else {
                "order"
            };
            if witnesses[category].is_null() {
                let index = a
                    .events
                    .iter()
                    .zip(&b.events)
                    .take_while(|(x, y)| x == y)
                    .count();
                witnesses[category] = json!({"input":input,"first_event_difference":order.then_some(index),
                    "original":a,"candidate":b});
            }
        }
        baseline.push(a.record(input));
        candidate.push(b.record(input));
    }
    let fingerprint =
        |records: &[Value]| digest(serde_json::to_vec(records).expect("JSON observations"));
    Ok(
        json!({"profile":profile,"cases":baseline.len(),"differences":differences,
        "effect_differences":effects,"outcome_differences":outcomes,"reads_after_release":late_reads,
        "invalid_reads":if profile==Profile::Borrowed {late_reads} else {0},
        "row_path":path,"witnesses":witnesses,
        "original_digest":fingerprint(&baseline),"candidate_digest":fingerprint(&candidate)}),
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    BoundedEquivalent,
    Different,
    Unknown,
}

#[derive(Serialize)]
pub struct Verification {
    pub verdict: Verdict,
    methods: Vec<Value>,
}

pub fn verify(original: [&Method; 2], generated: &[&Method], loader: &str) -> Verification {
    let mut verdict = Verdict::BoundedEquivalent;
    let mut methods = vec![];
    for method in original {
        let mut profiles = vec![];
        for profile in [Profile::Owned, Profile::Borrowed] {
            let report = match compare_profile(method, generated, loader, profile) {
                Ok(report) => {
                    if report["differences"] != 0 {
                        verdict = Verdict::Different;
                    }
                    report
                }
                Err(reason) => {
                    if verdict != Verdict::Different {
                        verdict = Verdict::Unknown;
                    }
                    json!({"profile":profile,"status":"unknown","reason":reason})
                }
            };
            profiles.push(report);
        }
        methods.push(json!({"symbol":method.symbol,"profiles":profiles}));
    }
    Verification { verdict, methods }
}

pub fn model() -> Value {
    json!({"version":1,"kind":"bounded_row_traces","cases_per_profile":inputs().count(),
        "rows":[0,1,2,3],"start":[-1,0,1,2,3,4],"width":[1,0,2],
        "fault_cases":inputs().filter(|i|i.fault!="none").collect::<Vec<_>>(),
        "profiles":["owned","borrowed"],
        "observables":["ordered_loader_and_iterator_events","return_or_raise","row_lifetime"],
        "assumptions":["explicit_positional_arguments","stable_dispatch","synchronous_iterator",
            "fresh_arrays","standard_integer_and_array_operations","stable_cells","private_helpers_and_allocations_unobserved"]})
}
