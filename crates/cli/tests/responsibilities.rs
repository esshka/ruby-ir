use serde_json::{Value, json};
use std::{fs, process::Command};

fn analyze(source: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("app")).unwrap();
    fs::write(
        dir.path().join("app/plan.rb"),
        format!("class Plan\n{source}\nend\n"),
    )
    .unwrap();
    let invoke = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
        if args[0] != "index" {
            c.env("RUBY_IR_RUBY", "/absent/ruby")
                .env("RUBY_IR_Z3", "/absent/z3");
        }
        let out = c.current_dir(dir.path()).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let initial = invoke(&["index", "."]);
    let args = ["responsibilities", "Plan#run"];
    let r = invoke(&args);
    assert_eq!(r, invoke(&args));
    assert_eq!(r["snapshot"], initial["snapshot"]);
    let d = r["data"]["definitions"][0]["responsibilities"].clone();
    let mut owned = std::collections::BTreeSet::new();
    for (i, u) in d["units"].as_array().unwrap().iter().enumerate() {
        assert_eq!(u["id"], i);
        for e in u["expressions"].as_array().unwrap() {
            assert!(owned.insert(e.as_u64().unwrap()));
        }
        for o in u["observations"].as_array().unwrap() {
            assert!(u["expressions"].as_array().unwrap().contains(&o["expr"]));
        }
    }
    d
}

fn edge(d: &Value, kind: &str, from: usize, to: usize) -> bool {
    d["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == kind && e["from"] == from && e["to"] == to)
}

#[test]
fn discovers_guarded_transition_with_shared_result() {
    let d = analyze(
        r#"def run(rows, stock, filter)
      left = stock
      batch = rows.active
      batch = batch.ready if filter
      batch.sorted.each do |row|
        next if row.units <= 0
        break if left == 0
        if left >= row.units
          qty = row.units
        else
          qty = left
        end
        record(count: qty)
        left -= qty
      end
    end"#,
    );
    let u = &d["units"];
    assert_eq!(u.as_array().unwrap().len(), 8);
    assert_eq!(u[1]["kind"], "iteration_source");
    assert_eq!(u[1]["roots"].as_array().unwrap().len(), 3);
    assert!(edge(&d, "operand", 1, 2));
    assert!(edge(&d, "activation", 2, 5));
    assert!(edge(&d, "control", 3, 4) && edge(&d, "control", 4, 7));
    assert!(!edge(&d, "control", 5, 6));
    assert!(edge(&d, "may_precede", 6, 7));
    assert!(edge(&d, "loop_carried", 7, 5) && edge(&d, "loop_carried", 7, 7));
    assert_eq!(
        d["state_paths"][0]["units_by_role"],
        json!({"initial":[0],"bound_witness":[3],"decrement_source":[5],"shared_argument":[6],"update":[7]})
    );
    let step = &d["state_paths"][0]["shared_steps"][0];
    assert_eq!(step["producer"], 5);
    assert_eq!(step["sends"], json!([6]));
    assert_eq!(step["update"], 7);
    let b = &d["boundaries"][0];
    assert_eq!(b["consumers"], json!([6, 7]));
    assert_eq!(b["requires_effect_review"], true);
    assert_eq!(b["value"], b["contract_roles"][0]["value"]);
    assert_eq!(
        d["state_contracts"][0]["candidates"][0]["status"],
        "conditional_candidate"
    );
}

#[test]
fn independent_reader_preserves_collection_producer() {
    let d =
        analyze("def run(rows)\n xs = rows.active\n audit(xs)\n xs.each { |x| record(x) }\nend");
    assert_eq!(d["units"][0]["kind"], "local_value");
    assert_eq!(d["boundaries"][0]["consumers"], json!([1, 2]));
    assert_eq!(d["state_contracts"], json!([]));
}

#[test]
fn mixed_definitions_and_duplicate_reads_are_not_shared_boundaries() {
    let d =
        analyze("def run(x, flag)\n y=x+1\n record(y,y)\n y=2 if flag\n consume(y)\n save(y)\nend");
    assert!(edge(&d, "data", 0, 3) && edge(&d, "data", 2, 3));
    assert_eq!(d["boundaries"], json!([]));
}

#[test]
fn must_control_stops_at_join_but_keeps_early_return() {
    let d = analyze(
        r#"def run(flag, x)
        return unless x
        if flag
          @seen = x
          x.done = true
        else
          notify(x)
        end
        finish(x)
    end"#,
    );
    assert_eq!(d["units"][2]["observations"][0]["kind"], "field_write");
    assert_eq!(d["units"][3]["kind"], "state_write");
    assert!(edge(&d, "control", 1, 2) && edge(&d, "control", 1, 4));
    assert!(edge(&d, "control", 0, 5) && !edge(&d, "control", 1, 5));
    assert!(!edge(&d, "may_precede", 3, 4));
}

#[test]
fn nested_parameters_keep_distinct_bindings() {
    let d = analyze(
        "def run(rows,x)\n rows.each do |x|\n x.parts.each { |x| push(x) }\n save(x)\n end\n show(x)\nend",
    );
    assert!(edge(&d, "data", 3, 4) && edge(&d, "data", 1, 5));
    assert!(!edge(&d, "data", 1, 4) && !edge(&d, "data", 1, 6));
    let u = &d["units"];
    assert_ne!(u[4]["inputs"], u[5]["inputs"]);
    assert_ne!(u[5]["inputs"], u[6]["inputs"]);
}

#[test]
fn unknown_block_has_lexical_evidence_only() {
    let d = analyze("def run(rows)\n transaction { rows.each { |x| push(x) } }\nend");
    assert_eq!(d["status"], "lexical_only");
    assert_eq!(d["limitation"]["reason"], "unmodeled_block_call");
    assert_eq!(d["units"][0]["reachability"], "untracked");
    for key in ["edges", "state_paths", "state_contracts", "boundaries"] {
        assert_eq!(d[key], json!([]));
    }
}

#[test]
fn dead_send_does_not_consume_data() {
    let d = analyze("def run(x)\n return x\n publish(x)\nend");
    assert_eq!(d["units"][1]["reachability"], "unreachable");
    assert_eq!(d["units"][1]["inputs"], json!([]));
    assert_eq!(d["edges"], json!([]));
}

#[test]
fn conditional_call_is_a_consumer_but_does_not_share_the_update_guard() {
    let d = analyze(
        r#"def run(rows, left, emit)
      rows.each do |row|
        qty = row.units
        record(qty) if emit
        left -= qty
      end
    end"#,
    );
    assert_eq!(d["boundaries"].as_array().unwrap().len(), 1);
    assert_eq!(d["state_paths"][0]["shared_steps"], json!([]));
    assert!(d["state_paths"][0]["units_by_role"]["shared_argument"].is_array());
}

#[test]
fn nested_state_write_prevents_candidate_even_with_two_consumers() {
    let d = analyze("def run(x)\n y = (@last = x)\n record(y)\n save(y)\nend");
    assert!(edge(&d, "data", 0, 1) && edge(&d, "data", 0, 2));
    assert_eq!(d["units"][0]["observations"][0]["kind"], "field_write");
    assert_eq!(d["boundaries"], json!([]));
}
