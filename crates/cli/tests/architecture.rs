use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

const SOURCE: &str = r#"# UTF-8 prefix — offset test
class Inventory
  def consume(items, remaining)
    items.each do |item|
      next if item.units <= 0
      break if remaining == 0
      if item.units < remaining
        allocated_quantity = item.units
      else
        allocated_quantity = remaining
      end
      record(item: item, units: allocated_quantity)
      remaining -= allocated_quantity
    end
  end
end
"#;

struct Repo(TempDir);
impl Repo {
    fn new(source: &str) -> Self {
        let r = Repo(tempfile::tempdir().unwrap());
        fs::create_dir_all(r.0.path().join("app/models")).unwrap();
        r.write(source);
        r.ok(&["index", "."]);
        r
    }
    fn write(&self, source: &str) {
        fs::write(self.0.path().join("app/models/inventory.rb"), source).unwrap();
    }
    fn cli(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
        c.current_dir(self.0.path()).args(args);
        c
    }
    fn output(&self, args: &[&str]) -> Output {
        self.cli(args).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> Value {
        let out = self.output(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

#[test]
fn generate_two_checked_candidates_without_touching_the_tree() {
    let r = Repo::new(SOURCE);
    let args = ["propose", "Inventory#consume", "--stable-read", "units"];
    let result = r.ok(&args);
    assert_eq!(result, r.ok(&args));
    let d = &result["data"];
    assert_eq!(d["helper"], "InventoryAllocation.quantity");
    let discovered = r.ok(&["responsibilities", "Inventory#consume"]);
    let boundary = &discovered["data"]["definitions"][0]["responsibilities"]["boundaries"][0];
    assert_eq!(boundary["value"], d["region"]["merged"]);
    assert_eq!(d["responsibility_boundary"], *boundary);
    assert_eq!(d["region"]["result"], "allocated_quantity");
    assert_eq!(d["region"]["destinations"][0]["name"], "record");
    let direct = &d["proposals"][0];
    assert_eq!(direct["status"], "equivalent_in_model");
    assert!(
        direct["helper_source"]
            .as_str()
            .unwrap()
            .contains("if item.units < remaining")
    );
    assert_eq!(direct["architecture"]["delta"]["total_decisions"], 0);
    assert_eq!(direct["architecture"]["delta"]["caller_decisions"], -1);
    assert_eq!(
        direct["architecture"]["shared_input_selectors"],
        json!(["units"])
    );
    assert_eq!(d["proposals"][1]["status"], "conditional");
    assert!(d["proposals"][1]["patch"].is_null());
    assert_eq!(d["ranking"]["strict_front"], json!(["keep", "pass_object"]));
    assert_eq!(d["ranking"]["extraction_choices"], json!(["pass_object"]));
    assert_eq!(d["ranking"]["conditional_front"], json!(["pass_value"]));
    assert_eq!(
        fs::read_to_string(r.0.path().join("app/models/inventory.rb")).unwrap(),
        SOURCE
    );
    assert!(
        !r.0.path()
            .join("app/models/inventory_allocation.rb")
            .exists()
    );
    assert_eq!(result["snapshot"], r.ok(&["stats"])["snapshot"]);
}

#[test]
fn generated_patch_reindexes_and_matches_original_assessment() {
    let r = Repo::new(SOURCE);
    let data = r.ok(&["propose", "Inventory#consume", "--helper", "StockRule.take"]);
    let d = &data["data"];
    assert_eq!(d["proposals"][1]["status"], "different");
    assert_eq!(d["helper_path"], "app/models/stock_rule.rb");
    let patch = d["proposals"][0]["patch"].as_str().unwrap();
    fs::write(r.0.path().join("candidate.patch"), patch).unwrap();
    let out = Command::new("git")
        .current_dir(r.0.path())
        .args(["apply", "candidate.patch"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    r.ok(&["index", ".", "--db", "new.sqlite3"]);
    let comparison = r.ok(&[
        "compare",
        "Inventory#consume",
        "--against",
        "new.sqlite3",
        "--helper",
        "StockRule.take",
    ]);
    assert_eq!(
        comparison["data"]["comparison"]["status"],
        "equivalent_in_model"
    );
    assert_eq!(
        comparison["data"]["architecture"],
        d["proposals"][0]["architecture"]
    );
}

#[test]
fn skip_regions_with_interference_or_a_different_reaching_write() {
    for src in [
        SOURCE.replace(
            "record(item:",
            "allocated_quantity = remaining\n      record(item:",
        ),
        SOURCE.replace(
            "allocated_quantity = item.units",
            "log(item)\n        allocated_quantity = item.units",
        ),
        SOURCE.replace(
            "if item.units < remaining",
            "if item.units < remaining # preserve this",
        ),
        SOURCE.replace("if item.units < remaining", "if item.price < remaining"),
    ] {
        let r = Repo::new(&src);
        let d = r.ok(&["propose", "Inventory#consume"]);
        assert_eq!(d["data"]["status"], "skipped");
        assert_eq!(d["data"]["proposals"], json!([]));
    }
}

#[test]
fn stale_sources_collisions_unsafe_names_and_missing_solver_do_not_emit_patches() {
    let r = Repo::new(SOURCE);
    let args = ["propose", "Inventory#consume"];
    let out = r
        .cli(&args)
        .env("RUBY_IR_Z3", "/missing/ruby-ir-z3")
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["data"]["ranking"]["decision"], "keep");
    assert!(
        report["data"]["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["patch"].is_null())
    );
    let invalid = r.output(&["propose", "Inventory#consume", "--helper", "Foo.bar\nend"]);
    assert!(!invalid.status.success());
    fs::write(
        r.0.path().join("app/models/inventory_allocation.rb"),
        "# pre-existing",
    )
    .unwrap();
    assert_eq!(r.ok(&args)["data"]["reason"], "helper_already_exists");
    r.write(&format!("# changed\n{SOURCE}"));
    let out = r.output(&args);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("stale_source"));
}
#[test]
fn architecture_is_snapshot_only_and_marks_incomplete_syntax() {
    let r = Repo::new("class Inventory; def consume(a); while ready; a.emit; end; end; end\n");
    let output = r
        .cli(&["architecture", "Inventory#consume"])
        .env("RUBY_IR_RUBY", "/missing/ruby")
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&output.stdout).unwrap();
    let a = &v["data"]["definitions"][0]["architecture"];
    assert!(a["method"]["opaque"].as_u64().unwrap() > 0);
    assert_eq!(a["regions"], json!([]));
}
