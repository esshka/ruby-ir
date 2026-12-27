//! Programs that differ must never be reported as equal, and a file that
//! cannot be read must be visible in the result.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

fn command(root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
    c.current_dir(root).args(args);
    c
}
fn run(root: &Path, args: &[&str]) -> Value {
    let out = command(root, args).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["data"].clone()
}
fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, src) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, src).unwrap();
    }
}
fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    run(dir.path(), &["index"]);
    dir
}

const CHANGES: [(&str, &str); 9] = [
    ("(1..n)", "(1...n)"),
    ("(n..)", "(..n)"),
    ("Pumps::ACTIVE", "Pumps::RETIRED"),
    ("::ACTIVE", "::RETIRED"),
    ("pumps.grep(/a#{n}/)", "pumps.grep(/a#{n}/i)"),
    ("pumps.grep(/a/)", "pumps.grep(/a/i)"),
    (
        "query(<<~SQL)\n      state = 1\n    SQL\n    pumps",
        "query(<<~SQL)\n      state = 2\n    SQL\n    pumps",
    ),
    (
        "query(<<-SQL)\n a\n b\n SQL\n    pumps",
        "query(<<-SQL)\n a\n c\n SQL\n    pumps",
    ),
    (
        "query(<<~SQL)\n      a\\n\n      b\n    SQL\n    pumps",
        "query(<<~'SQL')\n      a\\n\n      b\n    SQL\n    pumps",
    ),
];

#[test]
fn a_changed_receiver_is_never_the_same_program() {
    let method = |receiver: &str| {
        format!(
            "class Mixer\n  def run(pumps, stock, n = 0)\n    {receiver}.each do |pump|\n      stock -= pump.demand\n    end\n  end\nend\n"
        )
    };
    let compare = |before: &str, after: &str| {
        let a = project(&[("lib/x.rb", &method(before))]);
        let b = project(&[("lib/x.rb", &method(after))]);
        let other = b.path().join(".ruby-ir/index.sqlite3");
        run(
            a.path(),
            &["compare", "Mixer#run", "--against", other.to_str().unwrap()],
        )
    };
    for (before, after) in CHANGES {
        let same = compare(before, before);
        assert_eq!(same["comparison"]["status"], "equivalent_in_model");
        let changed = compare(before, after);
        assert_eq!(changed["safety"]["decision"], "unverified", "{after}");
        assert_eq!(
            changed["comparison"]["reason"],
            "signature_or_prefix_changed"
        );
    }
}

#[test]
fn a_pattern_has_a_hole_for_each_changed_token() {
    for (left, right) in CHANGES {
        let src = format!(
            "class P\n  def a(pumps, n)\n    {left}\n  end\n  def b(pumps, n)\n    {right}\n  end\nend\n"
        );
        let p = project(&[("lib/x.rb", &src)]);
        let d = run(p.path(), &["pattern", "P#a", "P#b"]);
        assert_eq!(d["pattern"]["metrics"]["variables"], 1, "{right}: {d}");
    }
}

const MIXER: &str = "class Mixer
  def dispense(pumps, stock)
    pumps.each do |pump|
      next if pump.demand <= 0
      break if stock == 0
      if stock >= pump.demand
        dose = pump.demand
      else
        dose = stock
      end
      log(pump: pump, dose: dose)
      stock -= dose
    end
  end
end
";

#[test]
fn proposals_refuse_a_helper_constant_that_ruby_resolves_elsewhere() {
    let args = ["propose", "Mixer#dispense", "--helper", "DosePolicy.choose"];
    let p = project(&[("app/x.rb", MIXER)]);
    assert_eq!(
        run(p.path(), &args)["proposals"][0]["status"],
        "equivalent_in_model"
    );
    for other in [
        "class Mixer; class DosePolicy; end; end",
        "class Base; DosePolicy = Struct.new(:a); end",
        "module DosePolicy; LIMIT = 1; end",
    ] {
        let p = project(&[("app/x.rb", MIXER), ("app/y.rb", other)]);
        let d = run(p.path(), &args);
        assert_eq!(d["reason"], "helper_already_exists", "{other}");
        assert_eq!(d["proposals"], json!([]));
    }
    let library = project(&[("lib/x.rb", MIXER)]);
    assert_eq!(
        run(library.path(), &args)["reason"],
        "expected_app_directory"
    );
}

const LISTINGS: &str = "module Listings
  def labels(source, position = 2, delimiter = ';')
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
  end

  def pairs(source, position = 2, delimiter = ';')
    names = [['v', 0]]
    index = 0
    table = read_rows(source, delimiter)
    table.each do |line|
      index += 1
      next if index < position
      if index == position
        line.each_with_index { |value, col| names << [value, col] }
        break
      end
    end
    names
  end
  # MORE
end
";

#[test]
fn realizations_refuse_names_and_visibility_that_break_the_generated_code() {
    let reasons = |more: &str, other: &str| {
        let src = LISTINGS.replace("# MORE", more);
        let p = project(&[("lib/x.rb", &src), ("lib/y.rb", other)]);
        let d = run(p.path(), &["realize", "Listings#labels", "Listings#pairs"]);
        ["yield_row", "extract_method", "reader_object"].map(|name| {
            let v = d["variants"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["strategy"] == name)
                .unwrap();
            if v["status"] == "blocked" {
                assert!(v["patch"].is_null());
                v["reason"].as_str().unwrap().to_owned()
            } else {
                v["status"].as_str().unwrap().to_owned()
            }
        })
    };
    let ok = "review";
    let used = "helper_already_exists";
    assert_eq!(reasons("", ""), [ok, ok, ok]);
    assert_eq!(reasons("module_function", ""), [ok, ok, ok]);
    let listed = "module_function_list";
    assert_eq!(
        reasons("module_function :labels, :pairs", ""),
        [listed, listed, ok]
    );
    assert_eq!(reasons("attr_accessor :with_label_row", ""), [used, ok, ok]);
    assert_eq!(
        reasons("", "class Base; def with_label_row(x) = x; end"),
        [used, ok, ok]
    );
    assert_eq!(
        reasons("", "class User; def f = with_label_row(1); end"),
        [used, ok, ok]
    );
    assert_eq!(
        reasons("", "class LabelReader; end"),
        [ok, ok, "constant_collision"]
    );
}

#[test]
fn hidden_writes_in_a_getter_block_stability() {
    let status = |helpers: &str| {
        let p = project(&[(
            "lib/x.rb",
            &format!("class Row\n{helpers}\nend\ndef f(p, n); p.units < n ? p.units : n; end"),
        )]);
        let d = run(p.path(), &["effects", "Object#f"]);
        d["definitions"][0]["effects"]["stability_groups"][0]["status"]
            .as_str()
            .unwrap_or_else(|| panic!("{d}"))
            .to_owned()
    };
    assert_eq!(status("def units; @units; end"), "conditional");
    for write in [
        "self.count += 1",
        "self.count ||= 1",
        "@@n += 1",
        "$n = 1",
        "@a, @b = @b, @a",
        "a.b, c = 1, 2",
        "cache[:x] ||= 1",
    ] {
        let src = format!("def units; {write}; @units; end");
        assert_eq!(status(&src), "candidate_write", "{write}");
    }
    let deep = "def units; one; end; def one; two; end; def two; @n = 1; end";
    assert_eq!(status(deep), "incomplete_lookup");
}

#[test]
fn unreadable_files_are_reported_and_do_not_hide_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        &[
            ("lib/good.rb", "class A; def f; 1; end; end"),
            ("lib/template.rb", "class <%= name %>\nend"),
        ],
    );
    fs::write(root.join("lib/latin.rb"), b"# caf\xe9\ndef g; end").unwrap();
    for (parsed, reused) in [(3, 0), (0, 3)] {
        let d = run(root, &["index"]);
        assert_eq!(d["skipped"], 2);
        assert_eq!(
            (&d["parsed"], &d["reused"]),
            (&json!(parsed), &json!(reused))
        );
    }
    assert_eq!(run(root, &["explain", "A#f"])["status"], "unique");
    let notes = run(root, &["diagnostics"]);
    assert_eq!(notes[0]["path"], "lib/latin.rb");
    assert_eq!(notes[0]["notes"][0], "skipped: source is not valid UTF-8");
    assert!(
        notes[1]["notes"][0]
            .as_str()
            .unwrap()
            .starts_with("skipped: Prism: L1 ")
    );
    write(root, &[("lib/template.rb", "class B; def h; end; end")]);
    assert_eq!(run(root, &["index"])["skipped"], 1);
}

#[test]
fn utf8_source_does_not_need_a_locale() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[("lib/x.rb", "class A\n  # café\n  def f; \"é\"; end\nend")],
    );
    let out = command(dir.path(), &["index"])
        .env_remove("LANG")
        .env_remove("LC_CTYPE")
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let d = run(dir.path(), &["ir", "A#f"]);
    let expr = &d["definitions"][0]["arena"]["exprs"][0];
    assert_eq!(expr["op"]["text"], "\"é\"");
}

#[test]
fn definitions_passed_to_a_send_are_indexed() {
    let p = project(&[(
        "lib/x.rb",
        "class A
  private_class_method def self.a; end
  memoize def b; end
  private memoize def c; end
  helper(:x, def d; end)
  configure(on: def e; end)
end",
    )]);
    for symbol in ["A.a", "A#b", "A#c", "A#d"] {
        assert_eq!(run(p.path(), &["explain", symbol])["status"], "unique");
    }
    assert_eq!(
        run(p.path(), &["diagnostics"])[0]["notes"],
        json!([
            "definition wrapped by memoize L3",
            "definition wrapped by memoize L4",
            "definition wrapped by helper L5",
            "unsupported definition L6"
        ])
    );
}

#[test]
fn a_class_from_a_factory_call_owns_the_methods_in_its_block() {
    let p = project(&[(
        "lib/x.rb",
        "module Billing
  Part = Data.define(:amount) do
    LIMIT = 3
    def total = amount * LIMIT
    def self.empty; new(0); end
  end
  Row = Struct.new(:id) { def key = id }
  HANDLER = build { def lost; end }
end",
    )]);
    for symbol in [
        "Billing::Part#total",
        "Billing::Part.empty",
        "Billing::Row#key",
    ] {
        assert_eq!(run(p.path(), &["explain", symbol])["status"], "unique");
    }
    assert_eq!(
        run(p.path(), &["diagnostics"])[0]["notes"],
        json!(["conditional definition L8"])
    );
}

#[test]
fn sites_include_sends_outside_methods_and_rake_files() {
    let p = project(&[
        (
            "app/order.rb",
            "class Order\n  scope :due, -> { settle(1) }\n  def pay; settle(2); end\nend",
        ),
        (
            "lib/tasks/orders.rake",
            "namespace :orders do\n  task(:pay) { Order.settle(3) }\nend",
        ),
    ]);
    let sites = run(p.path(), &["sites", "settle"])["sites"].clone();
    let places: Vec<_> = sites
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["in"].as_str().unwrap(), s["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(places, [("Order", 2), ("Order#pay", 3), ("Object", 2)]);
}
