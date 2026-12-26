use serde_json::{Value, json};
use std::{fs, process::Command};

const SOURCE: &str = r#"def run(rows)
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

fn analyze(source: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("app")).unwrap();
    let path = dir.path().join("app/stock.rb");
    fs::write(&path, format!("class Stock\n{source}\nend\n")).unwrap();
    let query = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
        if args[0] != "index" {
            cmd.env("RUBY_IR_RUBY", "/missing/ruby")
                .env("RUBY_IR_Z3", "/missing/z3");
        }
        let result = cmd.current_dir(dir.path()).args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let index = query(&["index", "."]);
    fs::write(path, "# changed after indexing").unwrap();
    let args = ["abstractions", "Stock#run"];
    let report = query(&args);
    assert_eq!(report, query(&args));
    assert_eq!(index["snapshot"], report["snapshot"]);
    let d = &report["data"]["definitions"][0]["abstractions"];
    if d["status"] == "modeled" {
        let r = query(&["responsibilities", "Stock#run"]);
        let g = &r["data"]["definitions"][0]["responsibilities"];
        for key in [
            "bindings",
            "edges",
            "state_contracts",
            "state_paths",
            "boundaries",
        ] {
            assert_eq!(d[key], g[key]);
        }
        for (i, c) in d["candidates"].as_array().unwrap().iter().enumerate() {
            assert_eq!(c["id"], i);
            for u in c["members"].as_array().unwrap() {
                assert!(!c["reasons"][u.to_string()].as_array().unwrap().is_empty());
            }
            if c["simulation"]["status"] == "review" {
                let ids = c["members"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                let state = c["states"][0].to_string();
                let mut args = vec!["simulate", "Stock#run", "--move-units", &ids];
                if state != "null" {
                    args.extend(["--move-state", &state]);
                }
                let s = query(&args);
                let plan = &s["data"]["definitions"][0]["simulation"]["scenarios"][4];
                for key in ["status", "metrics", "interfaces", "obligations", "behavior"] {
                    assert_eq!(c["simulation"][key], plan[key]);
                }
            }
        }
    }
    d.clone()
}

#[test]
fn discovers_nested_hypotheses_and_retains_external_effect() {
    let d = analyze(SOURCE);
    let c = &d["candidates"];
    assert_eq!(c.as_array().unwrap().len(), 3);
    assert_eq!(c[0]["members"], json!([5]));
    assert_eq!(c[1]["members"], json!([0, 4, 5, 7]));
    assert_eq!(c[2]["members"], json!([0, 2, 3, 4, 5, 7]));
    assert_eq!(c[2]["contains"], json!([0, 1]));
    assert_eq!(c[2]["interface"]["external_effects"], json!([6]));
    assert_eq!(c[2]["interface"]["operand_sources"], json!([1]));
    assert_eq!(c[1]["access"][0]["readers"], json!([4, 5, 7]));
    assert_eq!(
        c[2]["reasons"]["3"],
        json!(["bound_witness", "controls_member"])
    );
    assert_eq!(
        c[1]["contracts"][0]["conditional_laws"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert_eq!(c[2]["simulation"]["target"], "StockAllocation");
    assert_eq!(c[2]["simulation"]["behavior"], "unverified");
}

#[test]
fn contract_adds_shared_decrement_even_when_it_does_not_read_state() {
    let d = analyze(
        "def run(rows)\n left=opening\n rows.each do |r|\n n=r.size\n emit(n)\n left-=n\n end\nend",
    );
    let c = &d["candidates"][1];
    assert_eq!(c["members"], json!([0, 3, 5]));
    assert_eq!(c["reasons"]["3"], json!(["decrement_source"]));
    assert_eq!(c["contracts"][0]["outside"][0]["role"], "shared_argument");
    assert_eq!(
        c["contracts"][0]["gaps"],
        json!(["decrement_bounds_not_established"])
    );
    assert_eq!(c["simulation"]["status"], "unsupported");
}

#[test]
fn single_loop_is_not_evidence_that_independent_slots_belong_together() {
    let d = analyze(
        "def run(rows)\n sum=0\n count=0\n rows.each do |r|\n v=r.x\n sum+=v\n count+=1\n end\nend",
    );
    let cs = d["candidates"].as_array().unwrap();
    assert_eq!(cs.len(), 4);
    assert!(
        cs.iter()
            .all(|c| c["states"].as_array().unwrap().len() == 1)
    );
    assert_eq!(cs[0]["reasons"]["4"], json!(["private_input"]));
    assert_eq!(cs[1]["interface"]["other_body_units"], json!([6]));
    assert_eq!(cs[0]["contracts"][0]["conditional_laws"], json!([]));
}

#[test]
fn coupled_updates_add_component_without_removing_alternatives() {
    let d = analyze(
        "def run(rows)\n a=0\n b=0\n c=0\n rows.each do |r|\n a+=r.x\n b+=a\n c+=b\n end\nend",
    );
    let cs = d["candidates"].as_array().unwrap();
    assert_eq!(cs.len(), 8);
    assert_eq!(cs[0]["state_boundary"]["closed"], false);
    assert_eq!(cs[6]["states"], json!([1, 2, 3]));
    assert_eq!(cs[6]["state_boundary"]["closed"], true);
    assert_eq!(cs[6]["simulation"]["reason"], "multiple_state_slots");
}

#[test]
fn external_reader_is_a_visible_gap_in_state_ownership() {
    let d = analyze(
        "def run(rows, stock)\n rows.each do |r|\n qty=r.n\n emit(qty)\n stock-=qty\n audit(stock)\n end\nend",
    );
    let c = &d["candidates"][1];
    assert_eq!(c["state_boundary"]["external_readers"], json!([5]));
    assert_eq!(c["state_boundary"]["closed"], false);
    assert_eq!(c["access"][0]["role"], "parameter");
    assert!(
        c["review"]
            .as_array()
            .unwrap()
            .contains(&json!("resolve_state_boundary"))
    );
}

#[test]
fn private_inputs_grow_backwards_and_stop_at_a_fork() {
    let d = analyze("def run(x)\n a=x+1\n audit(a)\n b=a*2\n c=b+1\n use(c)\n store(c)\nend");
    let cs = &d["candidates"];
    assert_eq!(cs[0]["members"], json!([0]));
    assert_eq!(cs[1]["members"], json!([2, 3]));
    assert_eq!(cs[1]["interface"]["inputs"], json!([1]));
    assert_eq!(cs[1]["reasons"]["2"], json!(["private_input"]));
}

#[test]
fn nested_loops_preserve_scope_and_flag_mixed_lifetimes() {
    let d = analyze(
        "def run(rows)\n total=0\n rows.each do |r|\n count=0\n r.parts.each do |item|\n count+=item.n\n end\n total+=count\n end\nend",
    );
    let c = &d["candidates"][4];
    assert_eq!(c["access"][0]["scope"], 0);
    assert_eq!(c["access"][1]["scope"], 1);
    assert!(
        c["review"]
            .as_array()
            .unwrap()
            .contains(&json!("different_state_lifetimes"))
    );
}

#[test]
fn collision_changes_feasibility_but_not_membership() {
    let d = analyze(&format!(
        "{SOURCE}\nend\nclass StockAllocation\n def amount = 0"
    ));
    let c = &d["candidates"][1];
    assert_eq!(c["members"], json!([0, 4, 5, 7]));
    assert_eq!(
        c["simulation"]["blockers"],
        json!(["indexed_owner_collision"])
    );
}

#[test]
fn unsupported_and_empty_graphs_are_distinguished() {
    let unknown = analyze("def run(x)\n transaction { emit(x) }\nend");
    assert_eq!(unknown["status"], "lexical_only");
    assert_eq!(unknown["candidates"], json!([]));
    let plain = analyze("def run(x)\n log(x)\nend");
    assert_eq!(plain["status"], "modeled");
    assert_eq!(plain["candidates"], json!([]));
}

#[test]
fn post_loop_value_is_distinct_from_a_live_observation() {
    let src = "def run(rows)\n sum=0\n rows.each do |r|\n sum+=r.n\n end\n sum\nend";
    let d = analyze(src);
    let access = &d["candidates"][0]["state_boundary"];
    assert_eq!(access["usage"], "after_loop_only");
    assert_eq!(
        access["observations"][0]["value"],
        d["state_contracts"][0]["after"]
    );
    assert_eq!(access["closed"], false);
    let mixed = analyze(&src.replace("sum+=r.n", "sum+=r.n\n audit(sum)"));
    let access = &mixed["candidates"][0]["state_boundary"];
    assert_eq!(access["usage"], "shared_or_unknown");
    assert_eq!(access["external_readers"].as_array().unwrap().len(), 2);
    assert_eq!(access["after_only_readers"].as_array().unwrap().len(), 1);
}
