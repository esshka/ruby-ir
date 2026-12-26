use serde_json::{Value, json};
use std::{fs, process::Command};

const BODY: &str = r#"def run(rows, left)
    rows.each do |row|
      next if row.units <= 0
      break if left == 0
      if left >= row.units
        qty = row.units
      else
        qty = left
      end
      stock_entries.build(row: row, count: qty)
      left -= qty
    end
  end"#;
const ROW: &str = "class Row\n def units = 1\nend";
const ENTRY: &str = "class StockEntry\n def count = 1\nend";

fn analyze(body: &str, collaborators: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("app")).unwrap();
    let path = dir.path().join("app/warehouse.rb");
    fs::write(
        &path,
        format!("class Warehouse\n{body}\nend\n{collaborators}\n"),
    )
    .unwrap();
    let invoke = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
        if args[0] != "index" {
            cmd.env("RUBY_IR_RUBY", "/absent/ruby")
                .env("RUBY_IR_Z3", "/absent/z3");
        }
        let result = cmd.current_dir(dir.path()).args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let snapshot = invoke(&["index", "."]);
    fs::write(path, "# working tree differs from snapshot").unwrap();
    let args = ["assignments", "Warehouse#run"];
    let r = invoke(&args);
    assert_eq!(r, invoke(&args));
    assert_eq!(r["snapshot"], snapshot["snapshot"]);
    let d = &r["data"]["definitions"][0]["assignments"];
    if d["status"] == "modeled" {
        let graph = invoke(&["responsibilities", "Warehouse#run"]);
        let g = &graph["data"]["definitions"][0]["responsibilities"];
        for key in [
            "state_paths",
            "state_contracts",
            "stability_groups",
            "bindings",
            "boundaries",
        ] {
            assert_eq!(d[key], g[key]);
        }
        for u in d["units"].as_array().unwrap() {
            let original = &g["units"][u["unit"].as_u64().unwrap() as usize];
            for key in ["kind", "inputs", "outputs", "roots", "contract_roles"] {
                assert_eq!(u[key], original[key]);
            }
        }
    }
    d.clone()
}

fn calc(d: &Value) -> &Value {
    d["units"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["kind"] == "value_choice")
        .unwrap()
}

fn placement<'a>(u: &'a Value, id: &str) -> &'a Value {
    u["placements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["candidate"] == id)
        .unwrap()
}

#[test]
fn compares_four_hosts_and_preserves_the_state_witnesses() {
    let body = BODY.replace("stock_entries", "stock_records");
    let entry = ENTRY.replace("StockEntry", "StockRecord");
    let d = analyze(
        &body,
        &format!("{ROW}\n{entry}\nclass Catalog\n def units = 0\nend"),
    );
    let u = calc(&d);
    assert_eq!(
        d["candidates"][1]["evidence"]["matches"][0]["selector_owner_count"],
        2
    );
    assert_eq!(
        d["candidates"][3]["evidence"]["helper"],
        "WarehouseAllocation.qty"
    );
    assert_eq!(u["frontier"], json!(["keep", "receiver:2:Row", "new:0"]));
    assert_eq!(
        placement(u, "collection:StockRecord")["dominated_by"],
        json!(["receiver:2:Row"])
    );
    assert_eq!(placement(u, "receiver:2:Row")["arguments"], json!([1]));
    assert_eq!(
        placement(u, "receiver:2:Row")["costs"]["external_input_sends"],
        0
    );
    assert_eq!(placement(u, "new:0")["costs"]["new_types"], 1);
    assert_eq!(placement(u, "new:0")["status"], "review");
    assert_eq!(u["contract_roles"][0]["role"], "decrement_source");
    assert_eq!(d["units"][2]["frontier"], json!(["keep"]));
    assert_eq!(d["units"][6]["move_blockers"][0], "captured_write");
}

#[test]
fn unrelated_namespaces_do_not_win_on_selector_alone() {
    let d = analyze(
        BODY,
        "class A\n def units = 1\nend\nclass B\n def units = 2\nend",
    );
    assert_eq!(calc(&d)["frontier"], json!(["keep", "new:0"]));
}

#[test]
fn ambiguity_and_duplicate_definitions_are_explicit_blockers() {
    let d = analyze(BODY, &format!("{ROW}\n{ROW}\nmodule Other\n{ROW}\nend"));
    let p = placement(calc(&d), "receiver:2:Row");
    assert_eq!(
        p["blockers"],
        json!(["ambiguous_definition", "ambiguous_receiver"])
    );
    assert_eq!(p["costs"], Value::Null);
    assert_eq!(calc(&d)["frontier"], json!(["keep", "new:0"]));
}

#[test]
fn collision_does_not_silently_reuse_existing_helper() {
    let d = analyze(BODY, "class WarehouseAllocation\n def self.qty = 1\nend");
    assert_eq!(
        placement(calc(&d), "new:0")["blockers"],
        json!(["indexed_owner_collision"])
    );
    assert_eq!(calc(&d)["frontier"], json!(["keep"]));
}

#[test]
fn unique_selector_is_a_reviewable_hypothesis_without_name_match() {
    let d = analyze(&BODY.replace("row", "part"), ROW);
    assert_eq!(d["candidates"][1]["evidence"]["basis"], "unique_selector");
    assert_eq!(placement(calc(&d), "receiver:2:Row")["status"], "review");
}

#[test]
fn shared_calculation_requiring_original_self_stays_local() {
    let d = analyze(
        "def run(row)\n x = @scale * row.units\n emit(x)\n save(x)\nend",
        ROW,
    );
    let u = &d["units"][0];
    assert_eq!(u["move_blockers"], json!(["requires_original_self"]));
    assert_eq!(u["frontier"], json!(["keep"]));
    assert_eq!(placement(u, "new:0")["status"], "blocked");
}

#[test]
fn named_collection_needs_index_and_actual_argument_use() {
    let entry = "class Record\n def count = 1\nend";
    let body = "def run(row)\n x=row.units\n log(records.build, x)\nend";
    let d = analyze(body, entry);
    assert_eq!(
        d["candidates"][1]["evidence"]["calls"][0]["producers"],
        json!([])
    );
    assert_eq!(d["units"][0]["placements"].as_array().unwrap().len(), 1);
    let d = analyze(body, "");
    assert_eq!(d["candidates"].as_array().unwrap().len(), 1);
}

#[test]
fn unknown_block_has_no_ranking() {
    let d = analyze("def run(row)\n transaction { log(row.units) }\nend", ROW);
    assert_eq!(d["status"], "lexical_only");
    assert_eq!(d["units"], json!([]));
    assert_eq!(d["candidates"], json!([]));
}

#[test]
fn same_parameter_name_in_two_scopes_is_not_one_receiver() {
    let d = analyze(
        r#"def run(rows, row)
      first = row.units
      log(first)
      rows.each do |row|
        second = row.units
        log(second)
      end
    end"#,
        ROW,
    );
    let ids: Vec<_> = d["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["mode"] == "receiver")
        .map(|h| &h["binding"])
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    for u in d["units"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|u| u["kind"] == "local_value")
    {
        let b = &u["inputs"][0];
        let id = format!("receiver:{b}:Row");
        assert_eq!(placement(u, &id)["status"], "review");
        assert_eq!(u["placements"].as_array().unwrap().len(), 2);
    }
}

#[test]
fn budget_overflow_does_not_rank_an_arbitrary_prefix() {
    let mut project = String::new();
    for i in 0..64 {
        project.push_str(&format!("module N{i}\n{ROW}\nend\n"));
    }
    let d = analyze(BODY, &project);
    assert_eq!(d["status"], "limited");
    assert_eq!(d["limitation"]["reason"], "candidate_budget");
    assert_eq!(d["units"], json!([]));
}

#[test]
fn unnamed_shared_boundary_is_not_passed_off_as_a_generated_helper() {
    let d = analyze("def run(x)\n y = x + 1\n log(y)\n emit(y)\nend", "");
    let h = &d["candidates"][1];
    assert_eq!(h["mode"], "new_class");
    assert!(h["owner"].is_null() && h["evidence"]["helper"].is_null());
    let u = &d["units"][0];
    assert_eq!(placement(u, "new:0")["dominated_by"], json!(["keep"]));
}
