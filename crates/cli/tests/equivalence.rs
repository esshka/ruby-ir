//! Two independent snapshots, no application or Ruby runtime during comparison.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn index(root: &Path, src: &str) {
    fs::create_dir_all(root.join("app")).unwrap();
    fs::write(root.join("app/example.rb"), src).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_ruby-ir"))
        .arg("--db")
        .arg(root.join("graph.db"))
        .arg("index")
        .arg(root)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
fn compare(before: &str, after: &str, extra: &[&str]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("before");
    let b = dir.path().join("after");
    index(&a, before);
    index(&b, after);
    let out = Command::new(env!("CARGO_BIN_EXE_ruby-ir"))
        .arg("--db")
        .arg(a.join("graph.db"))
        .args(["compare", "Object#f", "--against"])
        .arg(b.join("graph.db"))
        .args(extra)
        .env("RUBY_IR_RUBY", "/not-installed")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    json["data"].clone()
}

const BEFORE: &str = "def f(xs, n)
 xs.each do |x|
   next if x.cost <= 0
   break if n == 0
   if n >= x.cost
     a = x.cost
   else
     a = n
   end
   record(row: x, amount: a)
   n -= a
 end
end";
const AFTER: &str = "def f(xs, n)
 xs.each do |x|
   next if x.cost <= 0
   break if n == 0
   a = Allocation.amount(n, x)
   record(row: x, amount: a)
   n -= a
 end
end
class Allocation
 def self.amount(balance, row)
   balance >= row.cost ? row.cost : balance
 end
end";
const HELPER: &[&str] = &["--helper", "Allocation.amount"];

#[test]
fn extraction_preserves_paths_and_profile_obligations() {
    let data = compare(BEFORE, AFTER, HELPER);
    let c = &data["comparison"];
    assert_eq!(c["status"], "equivalent_in_model", "{c}");
    assert_eq!(c["path_count"]["pairs"], 16);
    assert_eq!(c["strict"]["counterexample"], Value::Null);
    assert_eq!(data["safety"]["decision"], "preserved_in_model");
    let laws = data["safety"]["transferred"].as_array().unwrap();
    assert_eq!(laws.len(), 5);
    let bounds = laws.iter().find(|l| l["law"] == "nonnegative").unwrap();
    assert_eq!(bounds["original_profiles"], json!(["contract"]));
}

#[test]
fn evaluated_arguments_are_not_substituted_twice() {
    let cached = AFTER
        .replace("amount(n, x)", "amount(n, x.cost)")
        .replace("row.cost", "row");
    let data = compare(
        BEFORE,
        &cached,
        &[
            "--helper",
            "Allocation.amount",
            "--stable-read",
            "cost",
            "--smt",
        ],
    );
    let c = &data["comparison"];
    assert_eq!(c["status"], "conditional", "{c}");
    assert_eq!(c["strict"]["checks"]["carried_value"], "different");
    assert_eq!(c["stable"]["status"], "equivalent");
    let ex = &c["strict"]["counterexample"];
    assert_ne!(ex["before"]["after"], ex["after"]["after"]);
    assert_eq!(data["safety"]["additional_pure_stable_read"], "cost");
    assert!(c["smt2"].as_str().unwrap().contains("(check-sat)"));
    assert!(!c["smt2"].as_str().unwrap().contains("Allocation"));
}

#[test]
fn different_amount_even_when_the_final_state_matches() {
    let bad = AFTER.replace("amount: a", "amount: a + 1");
    let data = compare(BEFORE, &bad, HELPER);
    assert_eq!(
        data["comparison"]["strict"]["checks"]["carried_value"],
        "equivalent"
    );
    assert_eq!(
        data["comparison"]["strict"]["checks"]["effects_and_writes"],
        "different"
    );
    assert_eq!(data["safety"]["decision"], "behavior_changed");
    assert_eq!(data["safety"]["transferred"], json!([]));
}

#[test]
fn swapping_update_with_send_is_observable() {
    let bad = AFTER.replace(
        "record(row: x, amount: a)\n   n -= a",
        "n -= a\n   record(row: x, amount: a)",
    );
    let data = compare(BEFORE, &bad, HELPER);
    assert_eq!(
        data["comparison"]["strict"]["checks"]["carried_value"],
        "equivalent"
    );
    assert_eq!(
        data["comparison"]["strict"]["checks"]["ordered_trace"],
        "different"
    );
}

#[test]
fn changing_break_to_next_is_observable_even_if_balance_matches() {
    let data = compare(BEFORE, &AFTER.replace("break if", "next if"), HELPER);
    assert_eq!(
        data["comparison"]["strict"]["checks"]["control"],
        "different"
    );
    let case = &data["comparison"]["strict"]["counterexample"];
    assert_eq!(case["before"]["outcome"], "break");
    assert_eq!(case["after"]["outcome"], "next");
}

#[test]
fn changed_guard_or_extra_call_is_detected() {
    let bad = AFTER.replace("record(row", "audit(x)\n   record(row");
    let data = compare(BEFORE, &bad, HELPER);
    assert_eq!(
        data["comparison"]["strict"]["checks"]["effects_and_writes"],
        "different"
    );
    let changed = compare(BEFORE, &AFTER.replace("cost <= 0", "cost < 0"), HELPER);
    assert_eq!(
        changed["comparison"]["strict"]["checks"]["control"],
        "different"
    );
}

#[test]
fn equivalent_arithmetic_and_disjoint_branch_pairs() {
    let a = "def f(xs,n); xs.each { |x| next if n == 0; n -= x.cost }; end";
    let b = "def f(xs,n); xs.each { |row| next if n == 0; n = (n + 0) - row.cost }; end";
    let data = compare(a, b, &[]);
    assert_eq!(
        data["comparison"]["status"], "equivalent_in_model",
        "{data}"
    );
}

#[test]
fn unsupported_comparisons_are_never_certified() {
    for (src, reason) in [
        (
            AFTER.replace("balance, row", "balance:, row:"),
            "helper_requires_plain_positional_parameters",
        ),
        (
            AFTER.replace("xs.each", "xs.reverse.each"),
            "signature_or_prefix_changed",
        ),
        (
            AFTER.replace("balance >= row.cost", "@memo = 1; balance >= row.cost"),
            "unsupported_expression",
        ),
        (
            format!("{AFTER}\nclass Allocation; def self.amount(a,b); a; end; end"),
            "expected_unique_helper",
        ),
        (
            format!("{AFTER}\ndef f(xs,n); end"),
            "expected_unique_definitions",
        ),
    ] {
        let data = compare(BEFORE, &src, HELPER);
        assert_eq!(data["safety"]["decision"], "unverified", "{data}");
        assert!(
            data["comparison"]["reason"]
                .as_str()
                .unwrap()
                .starts_with(reason),
            "{data}"
        );
    }
}
