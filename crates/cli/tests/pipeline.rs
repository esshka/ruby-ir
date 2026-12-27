use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

struct Project(TempDir);
impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("app")).unwrap();
        Self(dir)
    }
    fn write(&self, file: &str, src: &str) {
        fs::write(self.0.path().join("app").join(file), src).unwrap()
    }
    fn invoke(&self, db: &str, args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
        cmd.arg("--db").arg(self.0.path().join(db)).args(args);
        if args[0] == "index" {
            cmd.arg(self.0.path());
        } else {
            cmd.env("RUBY_IR_RUBY", "/not-installed");
        }
        cmd.output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> Value {
        let out = self.invoke("index.sqlite3", args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn index(&self) -> Value {
        self.ok(&["index"])
    }
}

#[test]
fn queries_do_not_load_ruby_and_snapshot_is_content_addressed() {
    let p = Project::new();
    p.write("a.rb","raise 'do not load me'\nmodule M; class A; def self.ok?; x; end; def ok?; y; end; end; end");
    let initial = p.index();
    let warm = p.index();
    assert_eq!(initial["snapshot"], warm["snapshot"]);
    assert_eq!(warm["data"]["reused"], 1);
    assert_eq!(
        p.ok(&["explain", "M::A.ok?"])["data"]["definitions"][0]["calls"][0]["name"],
        "x"
    );
    assert_eq!(
        p.ok(&["explain", "M::A#ok?"])["data"]["definitions"][0]["calls"][0]["name"],
        "y"
    );
    let second = p.invoke("second.sqlite3", &["index"]);
    let x: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(initial["snapshot"], x["snapshot"]);
}
#[test]
fn stale_calls_are_removed_and_reopened_classes_are_ambiguous() {
    let p = Project::new();
    p.write("a.rb", "class A; def f; g; end; def g; first; end; end");
    p.write("b.rb", "class A; def g; other; end; end");
    p.index();
    assert_eq!(p.ok(&["explain", "A#g"])["data"]["status"], "ambiguous");
    let hits = || {
        p.ok(&["explain", "A#f"])["data"]["definitions"][0]["calls"][0]["lookup"]["matches"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(hits(), 2);
    p.write("b.rb", "class A; def renamed; x; end; end");
    let diff = p.index();
    assert_eq!(diff["data"]["parsed"], 1);
    assert_eq!(diff["data"]["reused"], 1);
    assert_eq!(hits(), 1);
    assert_eq!(p.ok(&["sites", "other"])["data"]["sites"], json!([]));
    fs::remove_file(p.0.path().join("app/b.rb")).unwrap();
    assert_eq!(p.index()["data"]["deleted"], 1);
    assert_eq!(p.ok(&["explain", "A#renamed"])["data"]["status"], "missing");
    assert_eq!(p.ok(&["sites", "x"])["data"]["sites"], json!([]));
}
#[cfg(unix)]
fn worker_that_dies_after_handshake(p: &Project) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = p.0.path().join("ruby");
    fs::write(
        &path,
        "#!/bin/sh\necho '{\"protocol\":4,\"ruby\":\"0\",\"prism\":\"0\"}'\nread -r line\n",
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}
#[cfg(unix)]
#[test]
fn dead_worker_rolls_back_whole_batch() {
    let p = Project::new();
    p.write("a.rb", "def old; ok; end");
    let base = p.index();
    p.write("a.rb", "def new; foo; end");
    let out = Command::new(env!("CARGO_BIN_EXE_ruby-ir"))
        .arg("--db")
        .arg(p.0.path().join("index.sqlite3"))
        .arg("index")
        .arg(p.0.path())
        .env("RUBY_IR_RUBY", worker_that_dies_after_handshake(&p))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("worker exited"));
    let read = p.ok(&["explain", "Object#old"]);
    assert_eq!(read["snapshot"], base["snapshot"]);
    assert_eq!(read["data"]["status"], "unique");
    assert_eq!(
        p.ok(&["explain", "Object#new"])["data"]["status"],
        "missing"
    );
}
#[test]
fn guard_path_and_sources() {
    let p = Project::new();
    p.write(
        "scheduler.rb",
        r#"class Scheduler
 def done?
   return if queue.empty? || queue.paused?
   x = first
   x = second if retrying?
   store(x)
 end
end"#,
    );
    p.index();
    let v = p.ok(&["flow", "Scheduler#done?"]);
    let f = &v["data"]["definitions"][0]["flow"];
    assert_eq!(f["steps"][1]["guards"], json!([[[0, false]]]));
    assert_eq!(f["steps"][3]["guards"], json!([[[0, false], [1, false]]]));
    assert_eq!(f["reads"][0]["possible_writes"], json!([5, 3]));
    assert_eq!(f["reads"][0]["entry_not_excluded"], false);
}
#[test]
fn elsif_and_unless_do_not_invert_guards() {
    let p = Project::new();
    p.write(
        "x.rb",
        "def check; return unless ok? && valid?; if a; one; elsif b; two; else; three; end; end",
    );
    p.index();
    let r = p.ok(&["flow", "Object#check"]);
    let s = &r["data"]["definitions"][0]["flow"]["steps"];
    assert_eq!(
        s[2]["guards"],
        json!([[[0, false]], [[0, true], [1, false]]])
    );
    assert_eq!(
        s[6]["guards"],
        json!([[[0, true], [1, true], [3, false], [5, true]]])
    );
}
#[test]
fn unsupported_body_retains_calls_and_safe_navigation() {
    let p = Project::new();
    p.write(
        "x.rb",
        "def check; while ready; xs.each { |x| x&.notify }; end; end",
    );
    p.index();
    assert_eq!(
        p.ok(&["flow", "Object#check"])["data"]["definitions"][0]["flow"]["status"],
        "unknown"
    );
    let e = p.ok(&["explain", "Object#check"]);
    let c = e["data"]["definitions"][0]["calls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "notify")
        .unwrap();
    assert_eq!(c["safe"], true);
    assert_eq!(c["lookup"]["kind"], "unknown_receiver");
}
#[test]
fn byte_spans_and_unknown_budget() {
    let p = Project::new();
    let src = format!(
        "# Example — UTF-8\ndef process; return if {}; end",
        vec!["a"; 65].join(" || ")
    );
    p.write("example.rb", &src);
    p.index();
    let v = p.ok(&["flow", "Object#process"]);
    let d = &v["data"]["definitions"][0];
    assert_eq!(d["span"]["start"], src.find("def ").unwrap());
    assert_eq!(d["flow"]["limitation"], "path_budget");
    let wide = format!("def wide; {} end", "return if a && b; ".repeat(7));
    p.write("wide.rb", &wide);
    p.index();
    assert_eq!(
        p.ok(&["flow", "Object#wide"])["data"]["definitions"][0]["flow"]["limitation"],
        "path_budget"
    );
}
#[test]
fn opaque_database_is_never_reinitialized() {
    let p = Project::new();
    let path = p.0.path().join("foreign.db");
    fs::write(&path, b"belongs to someone else").unwrap();
    assert!(!p.invoke("foreign.db", &["index"]).status.success());
    assert_eq!(fs::read(path).unwrap(), b"belongs to someone else");
}

fn definition(p: &Project, query: &str, symbol: &str) -> Value {
    let v = p.ok(&[query, symbol]);
    assert_eq!(v["ir_version"], 4);
    assert_eq!(v["data"]["status"], "unique");
    v["data"]["definitions"][0].clone()
}

#[test]
fn nested_scopes_follow_depth_preserve_shadowing_and_separate_block_flow() {
    let p = Project::new();
    p.write(
        "x.rb",
        r#"def pay(xs, total = 0, item: nil, &fn)
  amount = 1
  xs.each do |item; amount|
    amount = item.due
    xs.each do |inner|
      next if inner.skip?
      break if total.zero?
      total -= amount
    end
  end
  xs.map(&fn)
end"#,
    );
    p.index();
    let b = definition(&p, "bindings", "Object#pay");
    let locals = b["bindings"].as_array().unwrap();
    let slot = |owner: usize, name: &str| {
        locals
            .iter()
            .find(|b| b["owner"] == owner && b["name"] == name)
            .unwrap()
    };
    let total = slot(0, "total");
    assert_eq!(total["default"], 0);
    assert_eq!(total["uses"][1]["depth"], 2);
    assert_eq!(total["uses"][1]["access"], "read_write");
    assert_eq!(total["uses"][1]["captured"], true);
    assert_eq!(slot(1, "amount")["role"], "block_local");
    assert_eq!(
        slot(1, "amount")["outer_same_name"],
        slot(0, "amount")["id"]
    );
    assert_eq!(slot(1, "amount")["uses"][1]["depth"], 1);
    assert_eq!(slot(1, "item")["outer_same_name"], slot(0, "item")["id"]);
    assert_eq!(slot(0, "item")["uses"], json!([]));
    assert_eq!(slot(0, "fn")["uses"][0]["access"], "read");
    assert_eq!(b["scopes"].as_array().unwrap().len(), 3);
    let f = definition(&p, "flow", "Object#pay");
    let flow = &f["flow"];
    assert_eq!(flow["steps"][1]["reads"], json!(["xs"]));
    assert_eq!(flow["steps"][2]["reads"], json!(["xs", "fn"]));
    let inner = &flow["blocks"][1];
    assert_eq!(
        inner["steps"][4]["guards"],
        json!([[[0, false], [2, false]]])
    );
    assert_eq!(inner["steps"][4]["reads"], json!(["total", "amount"]));
    assert_eq!(inner["steps"][4]["write_ref"]["local"], total["id"]);
    assert_eq!(inner["reads"][2]["entry_not_excluded"], true);
    assert_eq!(inner["reads"][2]["possible_writes"], json!([]));
}

#[test]
fn implicit_parameters_and_lambda_have_separate_slots() {
    let p = Project::new();
    p.write(
        "x.rb",
        "def f(xs); xs.map { _2 }; xs.select { it.ok? }; ->(x) { return x }; end",
    );
    p.index();
    let b = definition(&p, "bindings", "Object#f");
    let locals = &b["bindings"];
    assert_eq!(locals[1]["role"], "numbered");
    assert_eq!(locals[2]["name"], "_2");
    assert_eq!(locals[2]["uses"][0]["depth"], 0);
    assert_eq!(locals[3]["role"], "it");
    assert_eq!(locals[3]["uses"][0]["scope"], 2);
    assert_eq!(b["scopes"][3]["kind"], "lambda");
    let f = definition(&p, "flow", "Object#f");
    assert_eq!(f["flow"]["blocks"][2]["steps"][0]["op"], "return");
}

#[test]
fn default_expression_send_before_assignment_and_setter_are_distinct() {
    let p = Project::new();
    let src = "def f(xs, tax: rate(xs)); price; price = 1; xs.each { |x| xs[x] = price }; yield(price); end";
    p.write("x.rb", src);
    p.index();
    let d = definition(&p, "ir", "Object#f");
    let a = &d["arena"];
    let exprs = a["exprs"].as_array().unwrap();
    let default = a["bindings"][1]["default"].as_u64().unwrap() as usize;
    assert_eq!(
        d["sites"][exprs[default]["op"]["site"].as_u64().unwrap() as usize]["name"],
        "rate"
    );
    assert_eq!(d["sites"][1]["name"], "price");
    let setter = exprs.iter().find(|e| e["op"]["setter"] == true).unwrap();
    assert_eq!(
        d["sites"][setter["op"]["site"].as_u64().unwrap() as usize]["name"],
        "[]="
    );
    assert_eq!(exprs.last().unwrap()["op"]["kind"], "yield");
    let b = definition(&p, "bindings", "Object#f");
    assert!(
        b["bindings"][0]["uses"]
            .as_array()
            .unwrap()
            .iter()
            .all(|u| u["access"] == "read")
    );
    assert_eq!(b["bindings"][2]["uses"][0]["access"], "write");
    assert_eq!(b["bindings"][2]["uses"][1]["captured"], true);
    assert_eq!(definition(&p, "ir", "Object#f"), d);
}

#[test]
fn conditional_assignment_does_not_kill_earlier_source_and_opaque_is_local() {
    let p = Project::new();
    p.write("x.rb","def f(xs); x = first; x ||= second; log(x); xs.each { |i| while run; report(i, x); end }; end");
    p.index();
    let flow = definition(&p, "flow", "Object#f");
    assert_eq!(flow["limitation"], "while_node");
    assert_eq!(flow["flow"]["status"], "local_syntax");
    assert_eq!(flow["flow"]["steps"][1]["conditional_write"], true);
    assert_eq!(flow["flow"]["reads"][1]["possible_writes"], json!([1, 0]));
    assert_eq!(flow["flow"]["blocks"][0]["status"], "unknown");
    let b = definition(&p, "bindings", "Object#f");
    assert_eq!(b["bindings"][1]["uses"][3]["captured"], true);
}

fn block_flow(src: &str) -> Value {
    let p = Project::new();
    p.write("sample.rb", src);
    p.index();
    let graph = definition(&p, "block-flow", "Object#f")["block_flow"].clone();
    assert_eq!(graph["status"], "modeled", "{graph}");
    graph
}

fn origins(graph: &Value, var: &str, line: u64) -> Vec<(u64, Option<u64>)> {
    let matches: Vec<_> = graph["reads"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["name"] == var && r["line"] == line)
        .collect();
    assert_eq!(matches.len(), 1);
    let mut hits: Vec<_> = matches[0]["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|src| {
            (
                graph["nodes"][src["node"].as_u64().unwrap() as usize]["line"]
                    .as_u64()
                    .unwrap(),
                src["via_repeat"].as_u64(),
            )
        })
        .collect();
    hits.sort();
    hits
}

#[test]
fn loop_carries_updates_and_next_preserves_unmodified_source() {
    let g = block_flow(
        "def f(xs)
 total = 100
 xs.each do |x|
   next if x.skip?
   break if total.zero?
   total -= x.amount
 end
 emit(total)
end",
    );
    assert_eq!(
        origins(&g, "total", 5),
        vec![(2, None), (2, Some(1)), (6, Some(1))]
    );
    assert_eq!(origins(&g, "total", 6), origins(&g, "total", 5));
    assert_eq!(
        origins(&g, "total", 8),
        vec![(2, None), (2, Some(1)), (6, None), (6, Some(1))]
    );
    assert_eq!(origins(&g, "x", 6), vec![(3, None)]);
    let t = &g["transfers"][0];
    assert_eq!(t["first"].as_array().unwrap().len(), 1);
    assert_eq!(t["repeat"].as_array().unwrap().len(), 2);
    assert_eq!(t["repeat"], t["after"]);
}

#[test]
fn no_phantom_initial_value_on_repeat_and_kill_after_loop() {
    let g = block_flow(
        "def f(xs)
 x = start
 xs.each do |a|
   consume(x)
   x = a
 end
 observe(x)
 x = last
 x
end",
    );
    assert_eq!(origins(&g, "x", 4), vec![(2, None), (5, Some(1))]);
    assert_eq!(origins(&g, "x", 7), vec![(2, None), (5, None)]);
    assert_eq!(origins(&g, "x", 9), vec![(8, None)]);
}

#[test]
fn break_and_nonlocal_return_do_not_feed_latch() {
    let g = block_flow(
        "def f(xs)
 x = start
 xs.each do |a|
   if a.bad?
     x = failure
     return x
   end
   x = a
   break
   x = dead
 end
 x
end",
    );
    assert_eq!(origins(&g, "x", 12), vec![(2, None), (8, None)]);
    assert_eq!(origins(&g, "x", 6), vec![(5, None)]);
    assert_eq!(g["transfers"][0]["repeat"], json!([]));
    assert!(
        g["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["line"] == 10 && n["reachable"] == false)
    );
    let edges = g["edges"].as_array().unwrap();
    assert!(
        edges
            .iter()
            .any(|e| e["kind"] == "return" && e["to"] == g["exit"])
    );
    assert!(
        edges
            .iter()
            .any(|e| e["kind"] == "break" && e["to"] == g["loops"][0]["resume"])
    );
}

#[test]
fn nested_iterations_reset_local_slots_and_target_innermost_loop() {
    let g = block_flow(
        "def f(xs)
 total = 0
 xs.each do |x; tmp|
   observe(tmp)
   tmp = x
   x.each do |item|
     total += item
     break if done?
     next
   end
   emit(total)
 end
 total
end",
    );
    assert_eq!(origins(&g, "tmp", 4), vec![(3, None)]);
    assert_eq!(origins(&g, "item", 7), vec![(6, None)]);
    assert_eq!(
        origins(&g, "total", 7),
        vec![(2, None), (2, Some(1)), (7, Some(1)), (7, Some(2))]
    );
    let inner = &g["loops"][1];
    let edges = g["edges"].as_array().unwrap();
    assert!(
        edges
            .iter()
            .any(|e| e["kind"] == "break" && e["to"] == inner["resume"])
    );
    assert!(
        edges
            .iter()
            .any(|e| e["kind"] == "next" && e["to"] == inner["latch"])
    );
    assert_eq!(g["transfers"].as_array().unwrap().len(), 2);
}

#[test]
fn shadowing_safe_navigation_and_conditional_updates() {
    let g = block_flow(
        "def f(xs)
 x = initial
 xs&.each { |x| x = other }
 consume(x)
 x ||= optional
 consume(x)
 xs&.each { x = changed }
 consume(x)
end",
    );
    assert_eq!(origins(&g, "x", 4), vec![(2, None)]);
    assert_eq!(origins(&g, "x", 6), vec![(2, None), (5, None)]);
    assert_eq!(origins(&g, "x", 8), vec![(2, None), (5, None), (7, None)]);
    assert_eq!(g["transfers"].as_array().unwrap().len(), 1);
    assert!(
        g["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "nil")
    );
}

#[test]
fn unmodeled_control_is_explicit_and_does_not_fall_back_to_linear_execution() {
    let p = Project::new();
    for (body, reason) in [
        ("transaction { x = 1 }", "unmodeled_block_call"),
        ("xs.map(&:name)", "block_argument"),
        ("-> { return 1 }", "detached_block_or_lambda"),
        ("while ready; go; end", "opaque_expression"),
        ("yield x", "dynamic_yield"),
        ("xs.each { |x = 1| x }", "block_parameters"),
    ] {
        p.write("sample.rb", &format!("def f; {body}; end"));
        p.index();
        let v = definition(&p, "block-flow", "Object#f");
        let g = &v["block_flow"];
        assert_eq!(g["status"], "unknown", "{body}");
        assert_eq!(g["limitation"]["reason"], reason);
        assert!(g.get("reads").is_none());
    }
}

#[test]
fn short_circuit_and_expression_order_control_writes() {
    let g = block_flow(
        "def f(xs)
 x = start
 ready? && (x = second)
 report(x)
 xs.each_with_object([]) { |item, acc| x += (x = item) }
 x
end",
    );
    assert_eq!(origins(&g, "x", 4), vec![(2, None), (3, None)]);
    assert_eq!(
        origins(&g, "x", 5),
        vec![(2, None), (3, None), (5, Some(1))]
    );
    let nodes = g["nodes"].as_array().unwrap();
    let update = nodes.iter().find(|n| n["operator"] == "+=").unwrap();
    assert_eq!(g["transfers"][0]["repeat"], json!([update["id"]]));
}

#[test]
fn optional_default_side_effects_and_excessive_depth_fail_closed() {
    let p = Project::new();
    let chain = ".call".repeat(150);
    p.write(
        "sample.rb",
        &format!("def f(a = (x = 1)); x; end\ndef deep; xs{chain}; end"),
    );
    p.index();
    for (symbol, reason) in [
        ("Object#f", "method_default_effect"),
        ("Object#deep", "nesting_budget"),
    ] {
        let d = definition(&p, "block-flow", symbol);
        assert_eq!(d["block_flow"]["limitation"]["reason"], reason);
    }
}

fn symbolic(src: &str, iterations: &str) -> Value {
    let p = Project::new();
    p.write("sample.rb", src);
    p.index();
    let args = ["provenance", "Object#f", "--iterations", iterations];
    let result = p.ok(&args);
    assert_eq!(result, p.ok(&args));
    assert_eq!(result["analysis_version"], 17);
    let report = &result["data"]["definitions"][0]["provenance"];
    assert_eq!(report["status"], "modeled", "{report}");
    report.clone()
}

fn term<'a>(p: &'a Value, id: &Value) -> &'a Value {
    &p["values"][id.as_u64().unwrap() as usize]
}

#[test]
fn loop_recurrence_links_the_next_input_to_the_guarded_update() {
    let p = symbolic(
        "def f(xs, balance)
 xs.each do |x|
   next if x.skip?
   break if balance.zero?
   balance -= x.due
 end
 use(balance)
end",
        "3",
    );
    let l = &p["loops"][0];
    let slot = &l["slots"][0];
    assert_eq!(slot["name"], "balance");
    assert_eq!(term(&p, &slot["current"])["kind"], "current");
    let phi = term(&p, &slot["next"]);
    assert_eq!(phi["arms"].as_array().unwrap().len(), 2);
    for o in l["outcomes"].as_array().unwrap() {
        let arms = phi["arms"].as_array().unwrap();
        assert_eq!(
            arms.iter().any(|a| a["guard"] == o["guard"]),
            o["kind"] != "break"
        );
        if o["kind"] == "normal" {
            let op = term(&p, &term(&p, &o["values"][0])["input"]);
            assert_eq!(op["name"], "-");
            assert_eq!(op["left"], slot["current"]);
            assert_eq!(term(&p, &op["right"])["name"], "due");
        } else {
            assert_eq!(o["values"][0], slot["current"]);
        }
    }
    let use_call = p["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "call" && e["line"] == 7)
        .unwrap();
    assert_eq!(term(&p, &use_call["value"])["args"][0], slot["after"]);
    assert_eq!(
        term(&p, &slot["after"])["arms"].as_array().unwrap().len(),
        3
    );
    let seq = &l["preview"];
    assert_eq!(seq[0]["inputs"][0], slot["initial"]);
    assert_eq!(seq[0]["next"], seq[1]["inputs"]);
    assert_eq!(seq[1]["next"], seq[2]["inputs"]);
    let items: Vec<_> = p["values"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["kind"] == "item")
        .map(|v| v["iteration"].clone())
        .collect();
    assert_eq!(items, vec![Value::Null, json!(1), json!(2), json!(3)]);
}

#[test]
fn joint_updates_preserve_order_and_fresh_block_locals() {
    let p = symbolic(
        "def f(xs, a, b)
 xs.each do |x; old|
   old = a
   a = b
   b = old + x
 end
end",
        "2",
    );
    let l = &p["loops"][0];
    let slots = &l["slots"];
    assert_eq!(slots.as_array().unwrap().len(), 2);
    let step = &l["preview"][1];
    let a = term(&p, &step["next"][0]);
    let b = term(&p, &step["next"][1]);
    assert_eq!(a["input"], step["inputs"][1]);
    let op = term(&p, &b["input"]);
    assert_eq!(op["name"], "+");
    assert_eq!(term(&p, &op["receiver"])["input"], step["inputs"][0]);
    assert_eq!(term(&p, &op["args"][0])["iteration"], 2);
}

#[test]
fn compound_assignment_uses_pre_rhs_value_and_preserves_call_identity() {
    let p = symbolic("def f(x); x += (x = price); x += price; end", "0");
    let terms = p["values"].as_array().unwrap();
    let ops: Vec<_> = terms.iter().filter(|t| t["kind"] == "operator").collect();
    assert_eq!(term(&p, &ops[0]["left"])["kind"], "parameter");
    let first_price = &term(&p, &ops[0]["right"])["input"];
    assert_eq!(term(&p, first_price)["name"], "price");
    assert_eq!(term(&p, &ops[1]["right"])["name"], "price");
    assert_ne!(*first_price, ops[1]["right"]);
}

#[test]
fn conditional_and_shadowed_writes_have_distinct_provenance() {
    let p = symbolic(
        "def f(xs, x); x ||= price; xs.each { |x| x += 1 }; use(x); end",
        "1",
    );
    assert_eq!(p["loops"][0]["slots"], json!([]));
    let call = p["values"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "use")
        .unwrap();
    let phi = term(&p, &call["args"][0]);
    assert_eq!(phi["kind"], "phi");
    assert!(
        phi["arms"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| term(&p, &a["value"])["kind"] == "parameter")
    );
}

#[test]
fn unconditional_exits_do_not_seed_the_next_activation() {
    for kind in ["return", "break"] {
        let p = symbolic(
            &format!("def f(xs,x); xs.each {{ x += 1; {kind} x }}; emit(x); end"),
            "4",
        );
        let l = &p["loops"][0];
        assert!(l["slots"][0]["next"].is_null());
        assert_eq!(l["preview"].as_array().unwrap().len(), 1);
        assert_eq!(l["outcomes"][0]["kind"], kind);
        if kind == "return" {
            assert_eq!(l["slots"][0]["initial"], l["slots"][0]["after"]);
        }
    }
}

#[test]
fn nested_summaries_compose_and_leaf_previews_remain_local() {
    let p = symbolic(
        "def f(xs, sum); xs.each { |x| x.each { |a| sum += a } }; end",
        "2",
    );
    let outer = &p["loops"][0];
    let inner = &p["loops"][1];
    assert_eq!(outer["preview_limitation"], "nested_iterator");
    assert_eq!(outer["slots"][0]["current"], inner["slots"][0]["initial"]);
    assert_eq!(inner["slots"][0]["after"], outer["slots"][0]["next"]);
    assert_eq!(inner["preview"].as_array().unwrap().len(), 2);
}

#[test]
fn unsupported_provenance_returns_no_partial_values_and_cli_bounds_preview() {
    let p = Project::new();
    p.write("x.rb", "def f; transaction { total += 1 }; end");
    p.index();
    let d = definition(&p, "provenance", "Object#f");
    assert_eq!(d["provenance"]["status"], "unknown");
    assert_eq!(
        d["provenance"]["limitation"]["reason"],
        "unmodeled_block_call"
    );
    assert!(d["provenance"].get("values").is_none());
    assert!(
        !p.invoke(
            "index.sqlite3",
            &["provenance", "Object#f", "--iterations", "9"]
        )
        .status
        .success()
    );
}

#[test]
fn symbolic_condition_selects_assignment_and_exposes_return_argument() {
    let p = symbolic("def f(x); y = x ? first : second; return y; end", "0");
    let event = p["events"].as_array().unwrap().last().unwrap();
    assert_eq!(event["kind"], "return");
    let phi = term(&p, &term(&p, &event["value"])["input"]);
    let arms = &phi["arms"];
    assert_eq!(term(&p, &arms[0]["value"])["name"], "first");
    assert_eq!(term(&p, &arms[1]["value"])["name"], "second");
    assert_eq!(term(&p, &arms[0]["guard"])["truthy"], true);
    assert_eq!(term(&p, &arms[1]["guard"])["truthy"], false);
}

#[test]
fn lazy_field_assignment_observes_old_field_before_call() {
    let p = symbolic("def f; x = (@memo ||= expensive); return x; end", "0");
    let events = p["events"].as_array().unwrap();
    let guard = term(&p, &events[0]["guard"]);
    assert_eq!(guard["truthy"], false);
    let phi = term(&p, &term(&p, &events[1]["value"])["input"]);
    assert_eq!(phi["arms"][0]["value"], guard["value"]);
    assert_eq!(term(&p, &guard["value"])["name"], "@memo");
    assert_eq!(phi["arms"][1]["value"], events[0]["value"]);
}

#[test]
fn safe_navigation_yields_nil_or_the_call_result() {
    let p = symbolic("def f(x); y = x&.price; return y; end", "0");
    let events = p["events"].as_array().unwrap();
    let phi = term(&p, &term(&p, &events.last().unwrap()["value"])["input"]);
    assert_eq!(phi["kind"], "phi");
    assert_eq!(term(&p, &phi["arms"][0]["value"])["kind"], "nil");
    assert_eq!(term(&p, &phi["arms"][1]["value"])["name"], "price");
}

#[test]
fn conditional_result_tests_the_merged_field_and_later_observations_are_fresh() {
    let p = symbolic("def f; if @x ||= expensive; emit(@x); end; end", "0");
    let events = p["events"].as_array().unwrap();
    let old = &term(&p, &events[0]["guard"])["value"];
    let guard = term(&p, &events[1]["guard"]);
    let predicate = &term(&p, &guard["right"])["value"];
    assert_eq!(term(&p, predicate)["kind"], "phi");
    assert_ne!(*old, term(&p, &events[1]["value"])["args"][0]);
}

fn inspect_design(src: &str) -> Value {
    let p = Project::new();
    p.write("example.rb", src);
    p.index();
    let result = definition(&p, "invariants", "Object#f");
    assert_eq!(result, definition(&p, "invariants", "Object#f"));
    result["invariants"].clone()
}

fn has_rule(v: &Value, rule: &str) -> bool {
    v["rewrites"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["rule"] == rule)
}
fn has_law(v: &Value, law: &str) -> bool {
    v["discoveries"][0]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["law"] == law)
}

#[test]
fn guarded_allocation_is_generic_and_preserves_assumptions() {
    let d = inspect_design(
        "def f(rows, stock)
 rows.each do |row|
   next if row.units <= 0
   break if stock == 0
   n = stock >= row.units ? row.units : stock
   record(n)
   stock -= n
 end
end",
    );
    assert!(has_rule(&d, "min"));
    assert_eq!(
        d["stability_groups"][0]["values"].as_array().unwrap().len(),
        3
    );
    assert_eq!(d["stability_groups"][0]["status"], "conditional");
    for law in [
        "conservation",
        "decrement_bounds",
        "nonnegative",
        "step_balance",
        "nonincreasing",
    ] {
        assert!(has_law(&d, law));
    }
    let laws = d["discoveries"][0]["candidates"].as_array().unwrap();
    let bounds = laws
        .iter()
        .find(|l| l["law"] == "decrement_bounds")
        .unwrap();
    assert_eq!(bounds["stability_groups"], json!([0]));
    assert!(
        bounds["requires"]
            .as_array()
            .unwrap()
            .contains(&json!("initial_nonnegative"))
    );
    assert!(laws.iter().all(|l| l["status"] == "conditional_candidate"));
    let conservation = laws.iter().find(|l| l["law"] == "conservation").unwrap();
    assert_eq!(conservation["stability_groups"], json!([]));
}

#[test]
fn missing_or_wrong_guard_cannot_establish_nonnegativity() {
    for condition in [
        "",
        "next if item >= 0",
        "next if other <= 0",
        "next if item <= 0 && flag",
    ] {
        let d = inspect_design(&format!(
            "def f(xs,x,other,flag)
 xs.each do |item|
  {condition}
  n = item <= x ? item : x
  x = x - n
 end
end"
        ));
        assert!(has_rule(&d, "min"));
        assert!(has_law(&d, "step_balance"));
        assert!(!has_law(&d, "nonnegative"), "{condition}");
        assert_eq!(
            d["discoveries"][0]["gaps"],
            json!(["decrement_bounds_not_established"])
        );
    }
}

#[test]
fn effects_in_helpers_and_unknown_intervening_calls_block_equivalence() {
    for (helpers, action, status) in [
        (
            "class Row; def units; @calls += 1; end; end",
            "",
            "candidate_write",
        ),
        (
            "class Row; def units; nested; end; def nested; @total ||= 1; end; end",
            "",
            "candidate_write",
        ),
        ("class Row; def units; rand; end; end", "", "volatile_hint"),
        ("", "change(row)", "interference"),
        ("", "@other = 1", "interference"),
    ] {
        let d = inspect_design(&format!(
            "{helpers}
def f(rows, n)
 rows.each do |row|
   next if row.units <= 0
   {action}
   a = n >= row.units ? row.units : n
   n -= a
 end
end"
        ));
        assert_eq!(d["stability_groups"][0]["status"], status);
        assert!(!has_rule(&d, "min"));
        assert!(!has_law(&d, "nonnegative"));
    }
}

#[test]
fn simplification_preserves_distinct_receivers_extrema_and_ruby_calls() {
    let d = inspect_design("def f(a,b); a.price >= b ? b : a.price; end");
    assert!(has_rule(&d, "min"));
    let mismatch = inspect_design("def f(a,b); a.price >= b ? b : b.price; end");
    assert!(!has_rule(&mismatch, "min"));
    assert!(!has_rule(&mismatch, "max"));
    let swapped = inspect_design("def f(a,b); a < b ? b : a; end");
    assert!(has_rule(&swapped, "max"));
    let simple = inspect_design("def f(a,b); x = a; y = b ? x : a; [a-a,a*1,a+0]; end");
    for rule in [
        "identical_inputs",
        "zero",
        "identity",
        "assignment_value",
        "complementary_paths",
    ] {
        assert!(has_rule(&simple, rule), "{rule}");
    }
}

#[test]
fn alternative_mutations_and_volatile_reads_do_not_create_false_laws() {
    let mixed =
        inspect_design("def f(xs, n); xs.each { |i| n += 1; next if i.zero?; n -= i }; end");
    assert_eq!(mixed["discoveries"][0]["candidates"], json!([]));
    let random = inspect_design("def f(n); n >= rand ? rand : n; end");
    assert_eq!(random["stability_groups"][0]["status"], "volatile_hint");
    assert!(!has_rule(&random, "min"));
    let max =
        inspect_design("def f(xs,x); xs.each { |i| next if i <= 0; x -= (x >= i ? x : i) }; end");
    assert!(has_rule(&max, "max"));
    assert!(!has_law(&max, "nonnegative"));
}

#[test]
fn effects_remain_visible_when_the_symbolic_pass_cannot_model_a_call() {
    let p = Project::new();
    p.write(
        "test.rb",
        "class A
 def literal; 42; end
 def observed; @value; end
 def mutate; transaction { @value ||= 5 }; end
 def setter(o); o.name = 1; end
end",
    );
    p.index();
    for (symbol, status) in [
        ("A#literal", "literal_result"),
        ("A#observed", "state_dependent"),
        ("A#mutate", "write_observed"),
        ("A#setter", "write_observed"),
    ] {
        let v = definition(&p, "effects", symbol);
        assert_eq!(v["effects"]["method"]["stability"], status);
    }
    let d = definition(&p, "simplify", "A#mutate");
    assert_eq!(d["simplify"]["status"], "unknown");
    assert!(d["simplify"].get("rewrites").is_none());
}

#[test]
fn selector_matches_do_not_resolve_dispatch_and_any_candidate_writer_blocks() {
    let p = Project::new();
    p.write(
        "x.rb",
        "class A; def size; @size; end; end
class B; def size; @size = 1; end; end
def f(o,x); o.size < x ? o.size : x; end",
    );
    p.index();
    let d = definition(&p, "simplify", "Object#f");
    let report = &d["simplify"];
    let group = &report["stability_groups"][0];
    assert_eq!(group["candidate_symbols"], json!(["A#size", "B#size"]));
    assert_eq!(group["blocking_symbols"], json!(["B#size"]));
    assert!(!has_rule(report, "min"));
    p.write(
        "x.rb",
        "class A; def size; @size; end; end
def f(o,x); o.size < x ? o.size : x; end",
    );
    p.index();
    let d = definition(&p, "simplify", "Object#f");
    assert_eq!(
        d["simplify"]["stability_groups"][0]["status"],
        "conditional"
    );
    assert!(has_rule(&d["simplify"], "min"));
}

#[test]
fn local_bound_requires_no_repeatability_hypothesis_and_tracks_early_exit() {
    let d = inspect_design(
        "def f(xs,n)
 xs.each do |item|
   break if n == 0
   next if item < 0
   n -= (item <= n ? item : n)
 end
end",
    );
    assert!(has_law(&d, "nonnegative"));
    for law in d["discoveries"][0]["candidates"].as_array().unwrap() {
        assert_eq!(law["stability_groups"], json!([]));
    }
}

fn verify_program(src: &str, steps: &str) -> Value {
    let project = Project::new();
    project.write("model.rb", src);
    project.index();
    project.ok(&["verify", "Object#f", "--steps", steps])["data"]["definitions"][0]["verification"]
        .clone()
}
fn law<'a>(v: &'a Value, name: &str) -> &'a Value {
    assert_eq!(v["status"], "checked", "{v}");
    v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["law"] == name)
        .unwrap()
}

#[test]
fn induction_needs_both_initial_and_observation_contracts() {
    let v = verify_program(
        "def f(rows, remaining)
 rows.each do |row|
   next if row.cost <= 0
   break if remaining == 0
   applied = remaining >= row.cost ? row.cost : remaining
   remaining -= applied
 end
end",
        "3",
    );
    assert_eq!(v["assumed_groups_in_stable_profiles"], json!([0]));
    assert_eq!(v["stability_groups"].as_array().unwrap().len(), 1);
    for name in ["step_balance", "conservation"] {
        assert_eq!(law(&v, name)["status"], "proven");
    }
    for name in ["nonnegative", "decrement_bounds", "nonincreasing"] {
        let c = law(&v, name);
        assert_eq!(c["status"], "conditional");
        for i in 0..3 {
            assert_eq!(c["profiles"][i]["status"], "violated");
        }
        assert_eq!(c["profiles"][3]["status"], "proven");
        assert_eq!(c["profiles"][3]["nonnegative_inductive"], true);
    }
    let failure = &law(&v, "nonnegative")["profiles"][1]["counterexample"];
    assert!(failure["trace"][0]["out"].as_i64().unwrap() < 0);
    assert_eq!(
        failure["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["name"] == "cost")
            .count(),
        3
    );
}

#[test]
fn bounded_failure_requires_a_reachable_prefix() {
    let src = "def f(xs); n = 3; xs.each { n -= 2 }; end";
    let one = verify_program(src, "1");
    assert_eq!(law(&one, "nonnegative")["status"], "unknown");
    let two = verify_program(src, "2");
    let check = law(&two, "nonnegative");
    assert_eq!(check["status"], "violated");
    let path = &check["profiles"][0]["counterexample"]["trace"];
    assert_eq!(path[0]["before"], 3);
    assert_eq!(path[0]["out"], 1);
    assert_eq!(path[1]["before"], 1);
    assert_eq!(path[1]["out"], -1);
    assert_eq!(law(&two, "nonincreasing")["status"], "proven");
}

#[test]
fn abstract_failure_after_break_does_not_create_a_witness() {
    let v = verify_program("def f(xs); x = 3; xs.each { x -= 2; break }; end", "4");
    let check = law(&v, "nonnegative");
    assert_eq!(check["status"], "unknown");
    assert_eq!(check["profiles"][0]["step_negation"], "sat");
    assert!(check["profiles"][0].get("counterexample").is_none());
}

#[test]
fn unreachable_contract_and_unsupported_operations_are_not_proofs() {
    let v = verify_program("def f(xs); x = -1; xs.each { x -= 1 }; end", "2");
    let check = law(&v, "nonnegative");
    assert_eq!(check["profiles"][1]["reason"], "infeasible_entry");
    assert_eq!(check["profiles"][0]["status"], "violated");
    for src in [
        "def f(xs,x); xs.each { |i| x -= i * 3 }; end",
        "def f(xs,x); xs.each { |i| x -= 1.5 }; end",
        "def f(xs,x); xs.each { |i| x -= i; return x }; end",
        "def f(xs,x,y); xs.each { |i| x -= i; y -= i }; end",
        "def f; transaction { save }; end",
    ] {
        let report = verify_program(src, "2");
        assert_eq!(report["status"], "unknown", "{src}");
        assert!(report.get("checks").is_none());
    }
}

#[test]
fn no_solver_is_an_explicit_unknown_and_invalid_step_bounds_are_refused() {
    let project = Project::new();
    project.write("a.rb", "def f(xs, n); xs.each { n -= 1 }; end");
    project.index();
    let out = Command::new(env!("CARGO_BIN_EXE_ruby-ir"))
        .arg("--db")
        .arg(project.0.path().join("index.sqlite3"))
        .args(["verify", "Object#f"])
        .env("RUBY_IR_Z3", "/missing/ruby-ir-z3")
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let report = &v["data"]["definitions"][0]["verification"];
    assert_eq!(report["reason"], "solver_unavailable");
    assert_eq!(report["status"], "unknown");
    for limit in ["0", "9"] {
        assert!(
            !project
                .invoke("index.sqlite3", &["verify", "Object#f", "--steps", limit])
                .status
                .success()
        );
    }
}
