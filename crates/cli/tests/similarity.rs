use serde_json::{Value, json};
use std::{fs, process::Command};
use tempfile::TempDir;

const SOURCE: &str = r#"def apply(rows)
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

fn renamed() -> String {
    SOURCE
        .replace("rows", "receipts")
        .replace("row", "receipt")
        .replace("left", "available")
        .replace("opening", "balance")
        .replace("qty", "take")
        .replace("units", "due")
        .replace("log(", "emit(")
}

struct Repo(TempDir);
impl Repo {
    fn new(methods: &[(&str, &str)]) -> Self {
        let r = Self(tempfile::tempdir().unwrap());
        fs::create_dir(r.0.path().join("app")).unwrap();
        let path = r.0.path().join("app/input.rb");
        let text = methods
            .iter()
            .map(|(name, body)| format!("class {name}\n {body}\nend\n"))
            .collect::<String>();
        fs::write(&path, text).unwrap();
        r.run(&["index", "."]);
        fs::write(path, "# changed since indexing").unwrap();
        r
    }
    fn run(&self, args: &[&str]) -> Value {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
        if args[0] != "index" {
            c.env("RUBY_IR_RUBY", "/missing/ruby")
                .env("RUBY_IR_Z3", "/missing/z3");
        }
        let result = c.current_dir(self.0.path()).args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }
    fn search(&self, options: &[&str]) -> Value {
        let args = [&["similar-abstractions", "Stock#apply"][..], options].concat();
        let result = self.run(&args);
        assert_eq!(result, self.run(&args));
        assert_eq!(result["snapshot"], self.run(&["stats"])["snapshot"]);
        result["data"].clone()
    }
}

#[test]
fn aliases_are_local_and_evidence_points_back_to_both_definitions() {
    let renamed = renamed().replace("apply(receipts)", "allocate(receipts)\n unused = 42");
    let repo = Repo::new(&[("Stock", SOURCE), ("Ledger", &renamed)]);
    let data = repo.search(&[]);
    let hit = repo.run(&["abstractions", "Ledger#allocate"]);
    let target = &hit["data"]["definitions"][0];
    assert_eq!(data["results"].as_array().unwrap().len(), 3);
    for r in data["results"].as_array().unwrap() {
        let n = &r["neighbors"][0];
        assert_eq!(n["definition"]["key"], target["key"]);
        assert_eq!(n["relation"], "same_profile");
        assert_eq!(n["basis_points"], 10000);
        assert_ne!(r["source"]["members"], n["target"]["members"]);
        assert!(
            n["review"]
                .as_array()
                .unwrap()
                .contains(&json!("selectors"))
        );
        assert!(
            n["review"]
                .as_array()
                .unwrap()
                .contains(&json!("behavior_unverified"))
        );
        assert!(
            n["alignment"]["pairs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["same_operations"] == true)
        );
    }
}

#[test]
fn direction_and_guard_changes_lower_score_without_claiming_a_rewrite() {
    let update = SOURCE.replace("left -= qty", "left += qty");
    let threshold = SOURCE.replace("row.units <= 0", "row.units <= 1");
    let repo = Repo::new(&[
        ("Stock", SOURCE),
        ("Other", SOURCE),
        ("Add", &update),
        ("Threshold", &threshold),
    ]);
    let d = repo.search(&["--candidate", "2"]);
    let r = &d["results"][0];
    assert_eq!(r["source"]["kind"], "process");
    assert_eq!(r["same_profile_definitions"], 1);
    assert_eq!(r["compared_definitions"], 3);
    let neighbors = r["neighbors"].as_array().unwrap();
    assert_eq!(neighbors[0]["definition"]["symbol"], "Other#apply");
    for n in &neighbors[1..] {
        assert_eq!(n["relation"], "partial_overlap");
        assert!(n["basis_points"].as_u64().unwrap() < 10000);
        assert!(
            n["different_components"]
                .as_array()
                .unwrap()
                .contains(&json!("expressions"))
        );
    }
    let add = neighbors
        .iter()
        .find(|n| n["definition"]["symbol"] == "Add#apply")
        .unwrap();
    assert_eq!(add["target"]["state_updates"], json!(["+="]));
    assert_eq!(add["target"]["shared_steps"], 0);
    assert_eq!(r["source"]["shared_steps"], 1);
    assert_ne!(
        add["target"]["conditional_laws"],
        r["source"]["conditional_laws"]
    );
}

#[test]
fn duplicate_reader_and_distinct_reader_are_not_the_same_profile() {
    let source = "def apply(x)\n y = x.first + x.first\n use(y)\n log(y)\n end";
    let target = source.replace(" + x.first", " + x.second");
    let d = Repo::new(&[("Stock", source), ("Other", &target)]).search(&[]);
    let n = &d["results"][0]["neighbors"][0];
    assert_eq!(n["relation"], "partial_overlap");
    assert_eq!(n["target"]["selectors"], json!(["first", "second"]));
    assert!(n["components"]["contracts"].is_null());
    assert!(n["components"]["flow"].is_null());
}

#[test]
fn preserves_direction_of_effect_order_and_detects_missing_guard() {
    let inverted = SOURCE.replace(
        "log(row: row, units: qty)\n      left -= qty",
        "left -= qty\n      log(row: row, units: qty)",
    );
    let guard = SOURCE.replace("break if left == 0", "");
    let d = Repo::new(&[
        ("Stock", SOURCE),
        ("Reordered", &inverted),
        ("Removed", &guard),
    ])
    .search(&["--candidate", "2"]);
    let ns = d["results"][0]["neighbors"].as_array().unwrap();
    let reordered = ns
        .iter()
        .find(|n| n["definition"]["symbol"] == "Reordered#apply")
        .unwrap();
    assert!(
        reordered["different_components"]
            .as_array()
            .unwrap()
            .contains(&json!("context"))
    );
    let removed = ns
        .iter()
        .find(|n| n["definition"]["symbol"] == "Removed#apply")
        .unwrap();
    assert_eq!(removed["alignment"]["source_only"], json!([4]));
}

#[test]
fn ranking_is_stable_and_limits_after_selecting_one_group_per_definition() {
    let simple = "def apply(x)\n y=x+1\n foo(y)\n bar(y)\nend";
    let twice = simple.replace("\nend", "\n z=x+1\n foo(z)\n bar(z)\nend");
    let r = Repo::new(&[("Stock", simple), ("Z", simple), ("A", &twice)]);
    let d = r.search(&["--limit", "1"]);
    let q = &d["results"][0];
    assert_eq!(q["compared_groups"], 3);
    assert_eq!(q["compared_definitions"], 2);
    assert_eq!(q["neighbors"].as_array().unwrap().len(), 1);
    assert_eq!(q["neighbors"][0]["definition"]["symbol"], "A#apply");
    assert_eq!(q["neighbors"][0]["target"]["candidate"], 0);
}

#[test]
fn no_self_matches_and_coverage_separates_missing_models() {
    let repo = Repo::new(&[
        ("Stock", SOURCE),
        ("Empty", "def apply(x) = x"),
        ("One", "def apply(x)\n y=x\n y\nend"),
        (
            "Unknown",
            "def apply(x)\n t=x\n transaction { emit(t) }\nend",
        ),
    ]);
    let d = repo.search(&["--candidate", "1"]);
    assert_eq!(d["coverage"]["other_definitions"], 3);
    assert_eq!(d["coverage"]["no_write"], 1);
    assert_eq!(d["coverage"]["no_groups"], 1);
    assert_eq!(d["coverage"]["limitations"]["unmodeled_block_call"], 1);
    assert_eq!(d["results"][0]["neighbors"], json!([]));
    assert_eq!(
        repo.search(&["--candidate", "99"])["limitation"]["reason"],
        "unknown_candidate"
    );
    assert_eq!(
        repo.run(&["similar-abstractions", "Empty#apply"])["data"]["limitation"]["reason"],
        "no_abstractions"
    );
    assert_eq!(
        repo.run(&["similar-abstractions", "Unknown#apply"])["data"]["limitation"]["reason"],
        "unmodeled_block_call"
    );
    assert_eq!(
        repo.run(&["similar-abstractions", "Nobody#apply"])["data"]["status"],
        "missing"
    );
}

#[test]
fn ambiguous_query_never_picks_a_definition_or_matches_itself() {
    let repo = Repo::new(&[("Stock", SOURCE), ("Stock", SOURCE)]);
    let d = repo.search(&[]);
    assert_eq!(d["status"], "ambiguous");
    assert_eq!(d["keys"].as_array().unwrap().len(), 2);
    assert_eq!(d["results"], json!([]));
}

#[test]
fn similarity_is_symmetric_and_counts_all_eligible_groups_before_limiting() {
    let altered = SOURCE.replace("row.units <= 0", "row.units < 1");
    let r = Repo::new(&[("Stock", SOURCE), ("Other", &altered)]);
    let a = r.search(&["--candidate", "2", "--limit", "1"]);
    let b = r.run(&["similar-abstractions", "Other#apply", "--candidate", "2"]);
    let x = &a["results"][0]["neighbors"][0];
    let y = &b["data"]["results"][0]["neighbors"][0];
    assert_eq!(x["basis_points"], y["basis_points"]);
    assert_eq!(
        x["components"]["expressions"]["source_excess_sample"],
        y["components"]["expressions"]["target_excess_sample"]
    );
    let r = Repo::new(&[("Stock", SOURCE), ("A", SOURCE), ("B", SOURCE)]);
    let data = r.search(&["--candidate", "2", "--limit", "1"]);
    let q = &data["results"][0];
    assert_eq!(q["same_profile_definitions"], 2);
    assert_eq!(q["groups_with_equal_evidence"]["shared_steps"], 2);
    assert_eq!(q["neighbors"].as_array().unwrap().len(), 1);
}
