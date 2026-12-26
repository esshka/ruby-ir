//! Direct mutation tests bypass the renderer. Identical method names can
//! denote either synchronous or delayed consumption.
use ir_analysis::design::realization::equivalence::{self, Verdict};
use ir_core::Frontend;
use ir_prism::Prism;
use serde_json::{Value, json};

fn program(wrapper: &str, operation: &str, tail: &str) -> String {
    format!(
        "module Table
  def first(file, start, sep)
    result = []
    {wrapper}
    result
  end
  def second(file, start, sep)
    []
  end
  def fetch_row(file, start, sep)
    pending = []
    n = 0
    rows = load_rows(file, sep)
    rows.each do |row|
      n += 1
      next if n < start
      if n == start
        {operation}
        break
      end
    end
    {tail}
  end
end"
    )
}

const ACTION: &str = "row.each { |cell| result << cell }";

fn compare(source: &str, variant: &str) -> (Verdict, Value) {
    let mut prism = Prism::start().unwrap();
    let a = prism.parse("a.rb", source).unwrap();
    let b = prism.parse("b.rb", variant).unwrap();
    let report = equivalence::verify(
        [&a.methods[0], &a.methods[1]],
        &b.methods.iter().collect::<Vec<_>>(),
        "load_rows",
    );
    (
        report.verdict,
        json!(report)["methods"][0]["profiles"][0].clone(),
    )
}

fn original() -> String {
    program(
        &format!(
            "n = 0
    rows = load_rows(file, sep)
    rows.each do |row|
      n += 1
      next if n < start
      if n == start
        {ACTION}
        break
      end
    end"
        ),
        "yield row",
        "pending",
    )
}

#[test]
fn detects_timing_change_under_the_same_helper_name() {
    let sync = program(
        &format!("fetch_row(file, start, sep) {{ |row| {ACTION} }}"),
        "yield row",
        "pending",
    );
    let delayed = program(
        &format!("fetch_row(file, start, sep).each {{ |row| {ACTION} }}"),
        "pending << row",
        "pending",
    );
    assert!(compare(&original(), &sync).0 == Verdict::BoundedEquivalent);
    let (verdict, profile) = compare(&original(), &delayed);
    assert!(verdict == Verdict::Different);
    assert_eq!(profile["outcome_differences"], 0);
    assert_eq!(profile["effect_differences"], 22);
}

#[test]
fn catches_changed_accumulator_without_an_external_order_change() {
    let text = original();
    let (verdict, profile) = compare(&text, &text.replace("result << cell", "result << [cell]"));
    assert!(verdict == Verdict::Different);
    assert_eq!(profile["effect_differences"], 0);
    assert_eq!(profile["outcome_differences"], 12);
    assert!(profile["witnesses"]["outcome"]["first_event_difference"].is_null());
}

#[test]
fn unknown_send_is_not_silently_pure() {
    let text = original();
    let (verdict, profile) = compare(
        &text,
        &text.replace("result << cell", "audit(cell); result << cell"),
    );
    assert!(verdict == Verdict::Unknown);
    assert_eq!(profile["reason"], "unresolved_dispatch");
}
