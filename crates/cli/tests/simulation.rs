use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, process::Command};

const BODY: &str = r#"def distribute(rows)
    left = opening
    rows.each do |row|
      next if row.units <= 0
      break if left == 0
      if left >= row.units
        qty = row.units
      else
        qty = left
      end
      log(row: row, units: qty)
      left -= qty
    end
  end"#;

fn simulate(source: &str, options: &[&str]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("app")).unwrap();
    let path = dir.path().join("app/stock.rb");
    fs::write(&path, format!("class Stock\n{source}\nend\n")).unwrap();
    let run = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
        if args[0] != "index" {
            c.env("RUBY_IR_RUBY", "/absent/ruby")
                .env("RUBY_IR_Z3", "/absent/z3");
        }
        let r = c.current_dir(dir.path()).args(args).output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        serde_json::from_slice::<Value>(&r.stdout).unwrap()
    };
    let original = run(&["index", "."]);
    fs::write(path, "# changed after indexing").unwrap();
    let args = [&["simulate", "Stock#distribute"][..], options].concat();
    let out = run(&args);
    assert_eq!(out, run(&args));
    assert_eq!(out["snapshot"], original["snapshot"]);
    let s = &out["data"]["definitions"][0]["simulation"];
    if s["status"] == "modeled" {
        let report = run(&["responsibilities", "Stock#distribute"]);
        let graph = &report["data"]["definitions"][0]["responsibilities"];
        assert_eq!(s["edges"], graph["edges"]);
        assert_eq!(s["contract"], graph["state_contracts"][0]);
        for p in s["scenarios"].as_array().unwrap() {
            if p["status"] == "blocked" {
                assert!(p["metrics"].is_null());
                continue;
            }
            let ids: Vec<_> = ["internal", "crossing"]
                .iter()
                .flat_map(|k| p["cut"][k].as_array().unwrap())
                .map(|id| id.as_u64().unwrap())
                .collect();
            assert_eq!(ids.len(), s["edges"].as_array().unwrap().len());
            assert_eq!(
                ids.iter().copied().collect::<BTreeSet<_>>(),
                (0..ids.len() as u64).collect()
            );
            let actions = p["schedule"].as_array().unwrap();
            let end = &actions[actions.len() - 3..];
            assert_eq!(end[0]["action"], "calculate");
            assert_eq!(end[1]["action"], "effect");
            assert_eq!(end[2]["action"], "commit");
            assert_eq!(end[2]["when"], "effect_succeeded");
            assert!(end.iter().all(|a| a["value"] == s["allocation"]["value"]));
        }
    }
    s.clone()
}

#[test]
fn four_ownership_projections_keep_effect_and_split_predicate() {
    let s = simulate(BODY, &[]);
    assert_eq!(s["target"], "StockAllocation");
    let p = &s["scenarios"];
    assert_eq!(p[0]["metrics"]["crossing_edges"], 0);
    assert_eq!(p[1]["plan"]["moved"], json!([5]));
    assert_eq!(p[1]["metrics"]["crossing_repeats"], 4);
    assert_eq!(p[2]["plan"]["moved"], json!([0, 4, 5, 7]));
    assert_eq!(p[1]["metrics"]["amount_transfers"], 1);
    assert_eq!(p[2]["metrics"]["amount_transfers"], 2);
    assert_eq!(p[2]["amount_path"][1]["to"], "target");
    assert_eq!(p[3]["metrics"]["amount_transfers"], 1);
    assert_eq!(p[2]["split_guards"], json!([4]));
    assert_eq!(p[2]["state"]["storage"], "instance_field");
    assert_eq!(p[2]["metrics"]["crossing_repeats"], 0);
    assert_eq!(p[2]["schedule"][0]["owner"], "caller");
    assert_eq!(p[2]["schedule"][1]["owner"], "target");
    assert_eq!(p[2]["interfaces"][2]["inputs"], json!([2]));
    assert_eq!(p[3]["plan"]["moved"], json!([0, 2, 3, 4, 5, 7]));
    assert_eq!(p[3]["interfaces"][2]["operation"], "yield_effect");
    assert_eq!(p[3]["interfaces"][2]["inputs"], json!([2, 3]));
    assert_eq!(p[3]["metrics"]["callbacks"], 1);
    for t in p[3]["state"]["outcomes"].as_array().unwrap() {
        assert_eq!(t["write"], t["outcome"] == "normal");
    }
}

#[test]
fn parameter_seed_and_absent_guard_do_not_require_fixed_ids() {
    let source = BODY
        .replace("(rows)\n    left = opening", "(rows, left)")
        .replace("      break if left == 0\n", "");
    let s = simulate(&source, &["--target", "StockPolicy"]);
    assert_eq!(s["target"], "StockPolicy");
    assert_eq!(s["allocation"]["seed"], Value::Null);
    assert_eq!(s["scenarios"][2]["plan"]["moved"], json!([3, 5]));
    assert_eq!(s["scenarios"][2]["interfaces"][0]["inputs"], json!([1]));
}

#[test]
fn custom_guard_and_calculation_can_move_without_the_state() {
    let s = simulate(BODY, &["--move-units", "5,3"]);
    let plan = &s["scenarios"][4];
    assert_eq!(plan["status"], "review");
    assert_eq!(plan["split_guards"], json!([3]));
    assert_eq!(plan["state"]["owner"], "caller");
    assert_eq!(plan["interfaces"][0]["inputs"], json!([2]));
    assert_eq!(plan["interfaces"][1]["inputs"], json!([1, 2]));
}

#[test]
fn custom_state_move_needs_one_owner_for_all_reads_and_writes() {
    let s = simulate(BODY, &["--move-units", "5", "--move-state", "1"]);
    assert_eq!(
        s["scenarios"][4]["blockers"],
        json!([
            "missing_initializer",
            "missing_state_writer",
            "state_reader_left_outside"
        ])
    );
    let s = simulate(BODY, &["--move-units", "0,4,5,7", "--move-state", "1"]);
    for key in ["state", "schedule", "interfaces", "metrics", "cut"] {
        assert_eq!(s["scenarios"][4][key], s["scenarios"][2][key]);
    }
}

#[test]
fn invalid_custom_move_does_not_pollute_other_plans() {
    let s = simulate(BODY, &["--move-units", "1,2,6,7,99"]);
    assert_eq!(
        s["scenarios"][4]["blockers"],
        json!([
            "collection_belongs_to_caller",
            "effect_must_remain_on_caller",
            "incomplete_iteration_body",
            "state_move_required",
            "unknown_unit"
        ])
    );
    assert_eq!(s["scenarios"][3]["status"], "review");
    let s = simulate(BODY, &["--move-units", "0,4,5,7", "--move-state", "3"]);
    assert_eq!(
        s["scenarios"][4]["blockers"],
        json!(["unknown_state_binding"])
    );
}

#[test]
fn nonportable_skip_blocks_only_plans_that_move_it() {
    let s = simulate(&BODY.replace("row.units <= 0", "ignored?(row)"), &[]);
    assert_eq!(s["scenarios"][2]["status"], "review");
    assert!(
        s["scenarios"][2]["obligations"]
            .as_array()
            .unwrap()
            .contains(&json!("review_contract_gaps"))
    );
    assert_eq!(
        s["scenarios"][3]["blockers"],
        json!(["unsupported_guard_context"])
    );
}

#[test]
fn refuses_collisions_and_invalid_names() {
    let s = simulate(BODY, &["--target", "Stock"]);
    assert_eq!(s["scenarios"][0]["status"], "baseline");
    assert_eq!(
        s["scenarios"][1]["blockers"],
        json!(["indexed_owner_collision"])
    );
    let s = simulate(BODY, &["--target", "../bad"]);
    assert_eq!(s["limitation"]["reason"], "invalid_target");
}

#[test]
fn does_not_claim_equivalence_for_inverted_order_or_post_loop_observation() {
    for source in [
        BODY.replace(
            "log(row: row, units: qty)\n      left -= qty",
            "left -= qty\n      log(row: row, units: qty)",
        ),
        BODY.replace("\n    end\n  end", "\n    end\n    left\n  end"),
    ] {
        let s = simulate(&source, &[]);
        assert_eq!(s["status"], "unsupported");
        assert_eq!(s["scenarios"], json!([]));
    }
}

#[test]
fn unsupported_block_retains_the_original_diagnostic() {
    let s = simulate(&BODY.replace("rows.each", "rows.transaction"), &[]);
    assert_eq!(s["status"], "lexical_only");
    assert_eq!(s["limitation"]["reason"], "unmodeled_block_call");
}
