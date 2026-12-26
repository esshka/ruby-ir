use serde_json::{Value, json};
use std::{fs, process::Command};
use tempfile::TempDir;

struct Repo(TempDir);

impl Repo {
    fn new(source: &str) -> Self {
        let r = Self(tempfile::tempdir().unwrap());
        fs::create_dir(r.0.path().join("app")).unwrap();
        let path = r.0.path().join("app/reader.rb");
        fs::write(&path, format!("class Reader\n{source}\nend\n")).unwrap();
        r.run(&["index", "."]);
        fs::write(path, "# source no longer matches the snapshot").unwrap();
        r
    }
    fn run(&self, args: &[&str]) -> Value {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
        if args[0] != "index" {
            command
                .env("RUBY_IR_RUBY", "/missing/ruby")
                .env("RUBY_IR_Z3", "/missing/z3");
        }
        let out = command
            .current_dir(self.0.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn pair(&self) -> Value {
        let args = ["pattern", "Reader#a", "Reader#b"];
        let out = self.run(&args);
        assert_eq!(out, self.run(&args));
        assert_eq!(out["snapshot"], self.run(&["stats"])["snapshot"]);
        out["data"].clone()
    }
}

// Decode the serialized DAG independently of the Rust interner.
fn expand(ir: &Value, root: &Value, substitution: Option<&str>) -> Value {
    let node = &ir["terms"][root.as_u64().unwrap() as usize];
    if node["head"]["kind"] == "hole" {
        let variable = &ir["variables"][node["head"]["id"].as_u64().unwrap() as usize];
        return expand(ir, &variable[substitution.unwrap()], None);
    }
    let children: Vec<_> = node["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| expand(ir, c, substitution))
        .collect();
    json!([node["head"], children])
}

fn checked(data: &Value) -> &Value {
    assert_eq!(data["status"], "generalized", "{data}");
    let ir = &data["pattern"];
    for side in ["left", "right"] {
        assert_eq!(
            expand(ir, &ir["root"], Some(side)),
            expand(ir, &ir["replay"][side]["source"], None)
        );
    }
    assert_eq!(ir["behavior"], "unverified");
    ir
}

const A: &str = r#"def a(records, start = 1)
    out = []
    k = 0
    records.each do |record|
      k += 1
      next if k < start
      if k == start
        record.each { |name| out << name }
        break
      end
    end
    out
  end"#;

fn pair() -> String {
    let b = A
        .replace("def a(", "def b(")
        .replace("out = []", "out = [['neutral', 5]]")
        .replace(
            "record.each { |name| out << name }",
            "record.each_with_index { |label, i| out << [label, i] }",
        );
    format!("{A}\n{b}")
}

#[test]
fn correlates_result_seed_and_block_without_losing_break() {
    let repo = Repo::new(&pair());
    let data = repo.pair();
    let ir = checked(&data);
    assert!(
        ir["outline"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().trim() == "H1")
    );
    assert_eq!(ir["metrics"]["variables"], 2);
    assert_eq!(
        ir["variables"][0]["occurrences"][0]["kind"],
        "assigned_value"
    );
    let occ = &ir["variables"][1]["occurrences"][0];
    assert_eq!(occ["kind"], "block_call");
    assert_eq!(occ["left"]["captures"], json!([2]));
    assert_eq!(occ["right"]["blocks"][0]["parameters"], json!([5, 6]));
    assert_eq!(ir["links"][0]["initializer"], 0);
    assert_eq!(ir["links"][0]["consumer"], 1);
    assert_eq!(
        ir["result_flow"]["right"]["receiver_uses"][0]["call"]["argument_shapes"][0]["bindings"],
        json!([5, 6])
    );
    let common: Vec<_> = ir["common"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| &ir["terms"][v["term"].as_u64().unwrap() as usize]["head"])
        .collect();
    for exit in ["next", "break"] {
        assert!(common.iter().any(|head| head["exit"] == exit));
    }
    let auto = repo.run(&["pattern", "Reader#a", "--candidate", "1"]);
    assert_eq!(auto["data"]["pattern"], *ir);
    assert_eq!(auto["data"]["right"]["symbol"], "Reader#b");
}

#[test]
fn repeated_disagreement_reuses_the_variable_without_caching_evaluations() {
    let data =
        Repo::new("def a = [first(), first(), first()]\ndef b = [other(), other(), third()]")
            .pair();
    let ir = checked(&data);
    assert_eq!(ir["metrics"]["variables"], 2);
    assert_eq!(ir["metrics"]["occurrences"], 3);
    assert_eq!(
        ir["variables"][0]["occurrences"].as_array().unwrap().len(),
        2
    );
    assert_ne!(
        ir["variables"][0]["occurrences"][0]["path"],
        ir["variables"][0]["occurrences"][1]["path"]
    );
}

#[test]
fn renaming_preserves_scopes_but_captures_are_not_parameters() {
    let source = "def a(x)\n x.each { |x| send_it(x) }\nend\ndef b(rows)\n rows.each { |r| send_it(r) }\nend";
    let same = Repo::new(source).pair();
    assert_eq!(checked(&same)["variables"], json!([]));
    let changed = Repo::new(&source.replace("send_it(r)", "send_it(rows)")).pair();
    let ir = checked(&changed);
    let occ = &ir["variables"][0]["occurrences"][0];
    assert_eq!(occ["left"]["reads"], json!([1]));
    assert_eq!(occ["right"]["captures"], json!([0]));
}

#[test]
fn sibling_blocks_have_distinct_variable_namespaces() {
    let a = "def a(xs)\n xs.each { |x| f(x,1) }\n xs.each { |x| f(x,1) }\nend";
    let b = a.replace("def a", "def b").replace("x,1", "x,2");
    let d = Repo::new(&format!("{a}\n{b}")).pair();
    let ir = checked(&d);
    assert_eq!(ir["metrics"]["variables"], 2);
    assert_eq!(ir["variables"][0]["left"], ir["variables"][1]["left"]);
}

#[test]
fn defaults_and_control_changes_are_preserved() {
    let d=Repo::new("def a(xs, n=1)\n xs.each { |x| next if x < n }\nend\ndef b(xs, n=2)\n xs.each { |x| break if x < n }\nend").pair();
    let ir = checked(&d);
    assert_eq!(ir["variables"][0]["occurrences"][0]["kind"], "literal");
    let jump = &ir["variables"][1]["occurrences"][0];
    assert_eq!(jump["left"]["jumps"][0]["exit"], "next");
    assert_eq!(jump["right"]["jumps"][0]["exit"], "break");
}

#[test]
fn implicit_receiver_and_safe_navigation_are_structural() {
    for right in ["x&.size", "size", "x.count"] {
        let d = Repo::new(&format!("def a(x) = x.size\ndef b(x) = {right}")).pair();
        let ir = checked(&d);
        assert_eq!(ir["metrics"]["variables"], 1);
        assert_eq!(ir["metrics"]["common_expressions"], 0);
    }
}

#[test]
fn rejects_mismatched_signatures_and_unsupported_ir() {
    for (source, reason) in [
        ("def a(x) = x\ndef b(x,y) = x", "incompatible_method_slots"),
        ("def a(x) = x\ndef b(x:) = x", "unsupported_parameters"),
        (
            "def a(x) = x\ndef b(x)\n log(x)\n x\nend",
            "incompatible_body_length",
        ),
        (
            "def a(x) = x\ndef b(x)\n while x\n log(x)\n end\nend",
            "opaque_expression",
        ),
    ] {
        let d = Repo::new(source).pair();
        assert_eq!(d["reason"], reason, "{d}");
        assert!(d["pattern"].is_null());
    }
}

#[test]
fn no_implicit_choice_among_multiple_equal_neighbors() {
    let source = format!("{}\n{}", pair(), A.replace("def a(", "def c("));
    let repo = Repo::new(&source);
    let data = repo.run(&["pattern", "Reader#a", "--candidate", "1"]);
    assert_eq!(
        data["data"]["reason"],
        "expected_one_same_profile_definition"
    );
    assert_eq!(data["data"]["detail"]["count"], 2);
    checked(&repo.pair());
    assert_eq!(
        repo.run(&["pattern", "Reader#a", "Reader#missing"])["data"]["reason"],
        "expected_unique_definitions"
    );
    assert_eq!(
        repo.run(&["pattern", "Reader#a", "Reader#a"])["data"]["reason"],
        "same_symbol"
    );
}
