use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

const FIRST: &str = r#"  def labels(source, position = 2, delimiter = ';')
    names = []
    index = 0
    table = read_rows(source, delimiter)
    table.each do |line|
      index += 1
      next if index < position
      if index == position
        line.each { |label| names << label }
        break
      end
    end
    names
  end"#;

fn source() -> String {
    let second = FIRST
        .replace("labels(", "pairs(")
        .replace("names = []", "names = [['Ω', 42]]")
        .replace(
            "line.each { |label| names << label }",
            "line.each_with_index { |value, col| names << [value, col] }",
        )
        .replace("names", "values")
        .replace("line", "record")
        .replace("source", "path");
    format!("# In-memory rewrite — UTF-8\nmodule Listings\n{FIRST}\n\n{second}\nend\n")
}

struct Repo(TempDir);
impl Repo {
    fn new(text: &str) -> Self {
        let r = Self(tempfile::tempdir().unwrap());
        fs::create_dir(r.0.path().join("app")).unwrap();
        r.write(text);
        r.ok(&["index", "."]);
        r
    }
    fn write(&self, text: &str) {
        fs::write(self.0.path().join("app/list.rb"), text).unwrap();
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ruby-ir"))
            .current_dir(self.0.path())
            .args(args)
            .env("RUBY_IR_Z3", "/absent/z3")
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> Value {
        let r = self.run(args);
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        serde_json::from_slice(&r.stdout).unwrap()
    }
    fn pair(&self) -> Value {
        self.ok(&["realize", "Listings#labels", "Listings#pairs"])["data"].clone()
    }
}
fn variant<'a>(data: &'a Value, name: &str) -> &'a Value {
    data["variants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["strategy"] == name)
        .unwrap()
}

#[test]
fn renders_reparsed_variants_from_renamed_terms_without_writes() {
    let text = source();
    let r = Repo::new(&text);
    let before = r.ok(&["stats"]);
    let d = r.pair();
    assert_eq!(d["status"], "evaluated", "{d}");
    assert_eq!(d["pattern"]["loader"], "read_rows");
    assert_eq!(d["variants"].as_array().unwrap().len(), 5);
    assert_eq!(d["baseline"]["total_decisions"], 4);
    for v in d["variants"].as_array().unwrap() {
        assert_eq!(v["checks"]["selection_loop"], true, "{v}");
        assert_eq!(v["behavior"], v["verification"]["verdict"]);
        assert_eq!(v["costs"]["total_decisions"], 2);
        assert_eq!(v["costs"]["entry_decisions"], 0);
        assert_eq!(v["delta"]["entry_decisions"], -4);
        if v["strategy"] == "return_row" {
            assert!(v["patch"].is_null());
            assert_eq!(v["status"], "behavior_changed");
        } else {
            assert_eq!(v["status"], "review");
            assert!(
                v["patch"]
                    .as_str()
                    .unwrap()
                    .starts_with("diff --git a/app/list.rb")
            );
        }
    }
    assert!(
        variant(&d, "yield_row")["wrappers"][1]
            .as_str()
            .unwrap()
            .contains("with_label_row(path, position, delimiter)")
    );
    assert!(
        variant(&d, "extract_method")["support"]
            .as_str()
            .unwrap()
            .contains("yield names, line")
    );
    assert_eq!(
        variant(&d, "reader_object")["constants"],
        json!(["LabelReader"])
    );
    assert_eq!(
        variant(&d, "projection_strategy")["constants"],
        json!(["LabelsProjection", "PairsProjection"])
    );
    assert_eq!(d, r.pair());
    assert_eq!(r.ok(&["stats"]), before);
    assert_eq!(
        fs::read_to_string(r.0.path().join("app/list.rb")).unwrap(),
        text
    );
}

#[test]
fn automatic_pair_matches_explicit_pair_and_reverse_uses_original_file_order() {
    let r = Repo::new(&source());
    let d = r.pair();
    let auto = r.ok(&["realize", "Listings#labels", "--candidate", "1"]);
    assert_eq!(auto["data"]["variants"], d["variants"]);
    let reverse = r.ok(&["realize", "Listings#pairs", "Listings#labels"]);
    let v = variant(&reverse["data"], "yield_row");
    let patch = v["patch"].as_str().unwrap();
    assert!(patch.find("+  def labels").unwrap() < patch.find("+  def pairs").unwrap());
    assert!(patch.contains("private :with_pair_row"));
}

#[test]
fn identical_but_changed_guard_cannot_be_silently_replaced() {
    for text in [
        source().replace("index < position", "index <= position"),
        source().replace("index += 1", "index += 2"),
    ] {
        let d = Repo::new(&text).pair();
        assert_eq!(d["reason"], "unsupported_selection_protocol");
        assert_eq!(d["variants"], json!([]));
    }
}

#[test]
fn projection_cannot_reorder_the_index_or_swallow_an_extra_effect() {
    let d = Repo::new(&source().replace("[value, col]", "[col, value]")).pair();
    assert_eq!(d["reason"], "unsupported_element_shape");
    let d = Repo::new(&source().replace("names << label", "audit(label); names << label")).pair();
    assert_eq!(d["reason"], "unsupported_row_body");
}

#[test]
fn isolates_helper_and_constant_collisions() {
    let text = source().replace(
        "module Listings",
        "module Listings\n  def with_label_row = nil\n  LabelReader = nil",
    );
    let d = Repo::new(&text).pair();
    assert_eq!(variant(&d, "yield_row")["reason"], "helper_already_exists");
    assert_eq!(variant(&d, "reader_object")["reason"], "constant_collision");
    assert_eq!(variant(&d, "extract_method")["status"], "review");
    assert!(
        !d["ranking"]["frontier"]
            .as_array()
            .unwrap()
            .contains(&json!("yield_row"))
    );
}

#[test]
fn unsupported_sources_and_missing_pair_are_diagnostic() {
    let d = Repo::new(&source().replace("index = 0", "index = 0 # keep")).pair();
    assert_eq!(d["reason"], "expected_simple_uncommented_def");
    let d = Repo::new(&source().replace("  def pairs", "  private\n  def pairs")).pair();
    assert_eq!(d["reason"], "expected_adjacent_definitions");
    let r = Repo::new(&source());
    assert_eq!(
        r.ok(&["realize", "Listings#labels", "Listings#missing"])["data"]["reason"],
        "expected_unique_definitions"
    );
}

#[test]
fn stale_source_is_never_patched() {
    let r = Repo::new(&source());
    r.write("# changed since index\n");
    let out = r.run(&["realize", "Listings#labels", "Listings#pairs"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("stale_source"));
    assert!(out.stdout.is_empty());
}

#[test]
fn distinguishes_expiry_from_order_even_when_values_match() {
    let d = Repo::new(&source()).pair();
    let delayed = variant(&d, "return_row");
    assert_eq!(delayed["behavior"], "different");
    for (i, selector) in ["each", "each_with_index"].iter().enumerate() {
        let profiles = &delayed["verification"]["methods"][i]["profiles"];
        let (owned, borrowed) = (&profiles[0], &profiles[1]);
        assert_eq!(owned["profile"], "owned");
        assert_eq!(owned["effect_differences"], 22);
        assert_eq!(owned["outcome_differences"], 0);
        assert_eq!(owned["invalid_reads"], 0);
        assert_eq!(owned["reads_after_release"], 20);
        assert_eq!(
            owned["row_path"]["steps"],
            json!(["acquire", "buffer", "release", "retrieve", "read"])
        );
        let order = &owned["witnesses"]["order"];
        assert_eq!(order["first_event_difference"], 2);
        assert_eq!(order["original"]["outcome"], order["candidate"]["outcome"]);
        assert_eq!(order["original"]["events"][2], json!([selector, 1]));
        assert_eq!(order["candidate"]["events"][2], json!(["release", 1]));
        assert_eq!(borrowed["profile"], "borrowed");
        assert_eq!(borrowed["invalid_reads"], 20);
        assert_eq!(borrowed["outcome_differences"], 20);
        let expiry = &borrowed["witnesses"]["outcome"];
        assert_eq!(
            expiry["candidate"]["outcome"],
            json!(["raise", "expired_row"])
        );
        assert_eq!(expiry["original"]["outcome"][0], "return");
        let cleanup = &borrowed["witnesses"]["cleanup"];
        assert_eq!(cleanup["input"]["fault"], "read_and_release");
        for side in ["original", "candidate"] {
            assert_eq!(cleanup[side]["outcome"], json!(["raise", "release_error"]));
        }
        assert_ne!(
            cleanup["original"]["events"],
            cleanup["candidate"]["events"]
        );
    }
    assert!(
        !d["ranking"]["comparisons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["strategy"] == "return_row")
    );
}

#[test]
fn follows_row_identity_through_yield_fields_and_projection() {
    let d = Repo::new(&source()).pair();
    for strategy in [
        "extract_method",
        "yield_row",
        "reader_object",
        "projection_strategy",
    ] {
        let v = variant(&d, strategy);
        assert_eq!(v["behavior"], "bounded_equivalent");
        for m in v["verification"]["methods"].as_array().unwrap() {
            for p in m["profiles"].as_array().unwrap() {
                assert_eq!(p["cases"], 77);
                assert_eq!(p["original_digest"], p["candidate_digest"]);
                assert_eq!(p["differences"], 0);
                assert_eq!(p["witnesses"], json!({}));
                let path = &p["row_path"];
                let hop = if strategy == "projection_strategy" {
                    "pass_argument"
                } else {
                    "yield"
                };
                assert_eq!(path["steps"], json!(["acquire", hop, "read", "release"]));
                assert_eq!(
                    path["original_steps"],
                    json!(["acquire", "read", "release"])
                );
                assert_eq!(path["after_release"], false);
                assert!(path["source"]["expr"].is_number() && path["consumer"]["line"].is_number());
            }
        }
    }
}

#[test]
fn unsupported_numeric_seed_keeps_candidates_out_of_review() {
    let d = Repo::new(&source().replace("42]]", "18446744073709551616]]")).pair();
    assert_eq!(d["variants"].as_array().unwrap().len(), 5);
    for v in d["variants"].as_array().unwrap() {
        // A counterexample on the first entry survives an inconclusive second entry.
        if v["strategy"] == "return_row" {
            assert_eq!(v["behavior"], "different");
            assert_eq!(v["status"], "behavior_changed");
        } else {
            assert_eq!(v["behavior"], "unknown");
            assert_eq!(v["status"], "unverified");
        }
        assert!(v["patch"].is_null());
        assert_eq!(
            v["verification"]["methods"][1]["profiles"][0]["reason"],
            "unsupported_integer"
        );
    }
    assert_eq!(d["ranking"]["frontier"], json!(["keep"]));
}
