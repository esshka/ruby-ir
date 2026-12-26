//! Exercise the actual stdio boundary, including negotiation and structured errors.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};
use tempfile::TempDir;

struct Client {
    child: Child,
    output: BufReader<ChildStdout>,
    id: usize,
}

impl Client {
    fn new(root: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ruby-ir"))
            .arg("mcp")
            .arg("--root")
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self {
            child,
            output,
            id: 0,
        };
        let info=client.rpc("initialize",json!({"protocolVersion":"2025-11-25","clientInfo":{"name":"test","version":"1"},"capabilities":{}}));
        assert_eq!(info["result"]["serverInfo"]["name"], "ruby-ir");
        assert!(info["result"]["capabilities"]["tools"].is_object());
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        client
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{msg}").unwrap();
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params,"id":self.id}));
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["id"], self.id);
        v
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let r = self.rpc("tools/call", json!({"name":name,"arguments":arguments}));
        assert!(r.get("error").is_none(), "{r}");
        let result = &r["result"];
        let data = &result["structuredContent"];
        assert_eq!(
            &serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap(),
            data
        );
        assert_eq!(result["isError"], data.get("error").is_some());
        data.clone()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

fn project() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("app")).unwrap();
    fs::write(
        dir.path().join("app/sample.rb"),
        "class Meter; def peak; samples.max; end; end",
    )
    .unwrap();
    dir
}

#[test]
fn discovery_index_and_queries_share_cli_evidence() {
    let dir = project();
    let mut c = Client::new(dir.path());
    let list = c.rpc("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 5);
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(
            tool["annotations"]["readOnlyHint"],
            tool["name"] != "ruby_ir_index"
        );
    }
    assert!(c.call("ruby_ir_stats", json!({}))["error"].is_string());
    let index = c.call("ruby_ir_index", json!({}));
    assert_eq!(index["data"]["parsed"], 1);
    let args = json!({"analysis":"explain","symbol":"Meter#peak"});
    let result = c.call("ruby_ir_analyze", args);
    let cli = Command::new(env!("CARGO_BIN_EXE_ruby-ir"))
        .current_dir(dir.path())
        .args(["explain", "Meter#peak"])
        .output()
        .unwrap();
    assert_eq!(
        result,
        serde_json::from_slice::<Value>(&cli.stdout).unwrap()
    );
    assert_eq!(result["snapshot"], index["snapshot"]);
    assert_eq!(
        c.call(
            "ruby_ir_sites",
            json!({"name":"samples","pointer":"/sites"})
        )["data"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(c.call("ruby_ir_index", json!({}))["data"]["reused"], 1);
}

#[test]
fn invalid_requests_cannot_change_paths_or_break_following_requests() {
    let dir = project();
    let mut c = Client::new(dir.path());
    let rejected = c.rpc(
        "tools/call",
        json!({"name":"ruby_ir_index","arguments":{"root":".."}}),
    );
    assert!(rejected["error"].is_object() || rejected["result"]["isError"] == true);
    assert!(!dir.path().join(".ruby-ir").exists());
    c.call("ruby_ir_index", json!({}));
    for (tool, params) in [
        (
            "ruby_ir_analyze",
            json!({"analysis":"verify","steps":0,"symbol":"Meter#peak"}),
        ),
        (
            "ruby_ir_pattern",
            json!({"left":"A#one","right":"A#two","candidate":0}),
        ),
        ("ruby_ir_stats", json!({"pointer":"/absent"})),
    ] {
        assert!(c.call(tool, params)["error"].is_string());
    }
    assert_eq!(c.call("ruby_ir_stats", json!({}))["data"]["files"], 1);
}

#[test]
fn copied_index_cannot_expose_another_project() {
    let a = project();
    let b = project();
    assert_eq!(
        Client::new(a.path()).call("ruby_ir_index", json!({}))["data"]["parsed"],
        1
    );
    fs::rename(a.path().join(".ruby-ir"), b.path().join(".ruby-ir")).unwrap();
    let mut c = Client::new(b.path());
    for tool in ["ruby_ir_stats", "ruby_ir_index"] {
        assert!(
            c.call(tool, json!({}))["error"]
                .as_str()
                .unwrap()
                .contains("another root")
        );
    }
}

#[test]
fn oversized_results_support_scoped_navigation() {
    let dir = project();
    let code = format!("class Meter; def peak; {} end; end", "sample; ".repeat(500));
    fs::write(dir.path().join("app/sample.rb"), code).unwrap();
    let mut c = Client::new(dir.path());
    c.call("ruby_ir_index", json!({}));
    let mut args = json!({"analysis":"ir","symbol":"Meter#peak"});
    let a = c.call("ruby_ir_analyze", args.clone());
    assert!(a["omitted"]["keys"].is_array());
    assert!(a["data"].is_null());
    args["pointer"] = json!("/definitions/0/sites/0/name");
    let b = c.call("ruby_ir_analyze", args);
    assert_eq!(b["snapshot"], a["snapshot"]);
    assert_eq!(b["data"], "sample");
}

#[cfg(unix)]
#[test]
fn redirected_index_is_rejected_before_creation() {
    let a = project();
    let b = project();
    std::os::unix::fs::symlink(a.path(), b.path().join(".ruby-ir")).unwrap();
    let r = Client::new(b.path()).call("ruby_ir_index", json!({}));
    assert!(r["error"].as_str().unwrap().contains("symlink"));
    assert!(!a.path().join("index.sqlite3").exists());
}
