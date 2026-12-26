//! Transfer only model-level properties of the observed transition and
//! effective decrement (before - after). Never upgrade a conditional proof.
use serde_json::{Value, json};

pub fn assess(comparison: &Value, baseline: Option<&Value>) -> Value {
    let stable = &comparison["stable"]["stable_read"];
    let (decision, allow) = match comparison["status"].as_str() {
        Some("equivalent_in_model") => ("preserved_in_model", true),
        Some("conditional") => ("requires_read_contract", true),
        Some("different") => ("behavior_changed", false),
        _ => ("unverified", false),
    };
    let mut differences = vec![];
    if let Some(checks) = comparison["strict"]["checks"].as_object() {
        for (name, result) in checks {
            if result == "different" {
                differences.push(name);
            }
        }
    }
    let mut transfer = vec![];
    if allow && let Some(checks) = baseline.and_then(|v| v["checks"].as_array()) {
        for law in checks {
            let profiles: Vec<_> = law["profiles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|case| case["status"] == "proven")
                .map(|case| &case["profile"])
                .collect();
            if !profiles.is_empty() {
                transfer.push(json!({"law":law["law"],"original_profiles":profiles}));
            }
        }
    }
    json!({
        "decision":decision, "strict_differences":differences,
        "additional_pure_stable_read":if decision=="requires_read_contract"{stable.clone()}else{Value::Null},
        "baseline_status":baseline.map(|v|&v["status"]),
        "baseline_reason":baseline.and_then(|v|v.get("reason")),
        "original_stability_groups":baseline.and_then(|v|v.get("stability_groups")),
        "transfer_scope":"carried_value_and_effective_decrement",
        "transferred":transfer,
        "review":["runtime_dispatch_and_visibility","constant_lookup_and_loading","unchanged_dependencies","monetary_types_and_rounding","exceptions_and_persistence"]
    })
}
