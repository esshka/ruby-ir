//! Each case is a small Git repository with a base commit and a later state.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

struct Repo(TempDir);
impl Repo {
    fn new(files: &[(&str, &str)]) -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        repo.git(&["init", "-q", "-b", "main"]);
        repo.write(files);
        repo.commit();
        repo
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn write(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = self.root().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(self.root())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
    fn commit(&self) {
        self.git(&["add", "."]);
        self.git(&["commit", "-q", "-m", "x"]);
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ruby-ir"));
        c.current_dir(self.root()).arg("review").args(args);
        c
    }
    fn review(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["data"].clone()
    }
}

fn kinds(data: &Value) -> Vec<(&str, &str)> {
    let methods = data["methods"].as_array().unwrap().iter();
    methods
        .map(|m| (m["symbol"].as_str().unwrap(), m["change"].as_str().unwrap()))
        .collect()
}
fn method<'a>(data: &'a Value, symbol: &str) -> &'a Value {
    let mut methods = data["methods"].as_array().unwrap().iter();
    methods.find(|m| m["symbol"] == symbol).unwrap()
}
fn callers<'a>(data: &'a Value, symbol: &str) -> Vec<(&'a str, bool)> {
    let callers = method(data, symbol)["callers"].as_array().unwrap().iter();
    callers
        .map(|c| (c["in"].as_str().unwrap(), c["in_diff"] == true))
        .collect()
}

#[test]
fn only_real_changes_are_listed() {
    let r = Repo::new(&[
        (
            "app/a.rb",
            "class A
  def same; one; end
  def edited; one; end
  def gone; one; end
  def query = <<~SQL
    select 1
  SQL
end",
        ),
        ("app/moved.rb", "class M; def stay; one; end; end"),
        ("app/quiet.rb", "class Q; def idle; end; end"),
    ]);
    fs::remove_file(r.root().join("app/moved.rb")).unwrap();
    r.write(&[
        (
            "app/a.rb",
            "# A comment moves each line.
class A
  def same; one; end
  def edited(x); one; end
  def query = <<~SQL
    select 2
  SQL
  def fresh; one; end
end",
        ),
        ("app/new_place.rb", "class M; def stay; one; end; end"),
    ]);
    let d = r.review(&["main"]);
    assert_eq!(
        kinds(&d),
        [
            ("A#edited", "changed"),
            ("A#fresh", "added"),
            ("A#gone", "removed"),
            ("A#query", "changed"),
        ]
    );
    assert_eq!(
        method(&d, "A#edited")["parameters"],
        json!({"before":"","after":"x"})
    );
    assert!(method(&d, "A#query").get("parameters").is_none());
    let files: Vec<_> = d["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["path"].as_str().unwrap(), f["change"].as_str().unwrap()))
        .collect();
    assert_eq!(
        files,
        [
            ("app/a.rb", "changed"),
            ("app/moved.rb", "removed"),
            ("app/new_place.rb", "added")
        ]
    );
}

#[test]
fn callers_cover_symbols_tasks_and_instances_but_not_other_classes() {
    let job = "module Billing; class Sync; def perform(id); end; end; end";
    let r = Repo::new(&[
        ("app/sync.rb", job),
        (
            "app/other.rb",
            "module Stock; class Sync; def perform; end; end
class Run; def go; Sync.new.perform; Sync.perform_later; end; end; end",
        ),
        (
            "app/order.rb",
            "class Order
  after_commit :push
  def push; Billing::Sync.perform_later(id); end
  def now; Billing::Sync.new(a(1)).perform(id); end
  def odd; Billing::Sync.new(1).tap { }.perform; end
end",
        ),
        (
            "lib/tasks/sync.rake",
            "task(:sync) { Billing::Sync.new.perform(1) }",
        ),
    ]);
    r.write(&[
        ("app/sync.rb", &job.replace("(id)", "(id, force)")),
        (
            "app/order.rb",
            "class Order
  after_commit :push
  def push; Billing::Sync.perform_later(id, true); end
  def now; Billing::Sync.new(a(1)).perform(id); end
  def odd; Billing::Sync.new(1).tap { }.perform; end
end",
        ),
    ]);
    let d = r.review(&["main"]);
    let perform = method(&d, "Billing::Sync#perform");
    assert_eq!(
        callers(&d, "Billing::Sync#perform"),
        [
            ("Order#now", false),
            ("Object", false),
            ("Order#odd", false)
        ]
    );
    assert_eq!(perform["callers"][2]["unresolved_receiver"], true);
    assert_eq!(perform["other_constant_receivers"], 1);
    assert_eq!(callers(&d, "Order#push"), [("Order", true)]);
    assert_eq!(
        method(&d, "Order#push")["callers"][0]["via"],
        "after_commit"
    );
    let uses = &d["classes"][0];
    assert_eq!(uses["owner"], "Billing::Sync");
    let names: Vec<_> = uses["uses"].as_array().unwrap().iter().collect();
    assert!(
        names
            .iter()
            .any(|u| u["name"] == "perform_later" && u["in_diff"] == true)
    );
    assert!(names.iter().all(|u| u["in"] != "Stock::Run#go"));
}

#[test]
fn a_removed_method_keeps_its_callers_and_frequent_names_are_counted() {
    let calls: String = (0..25)
        .map(|i| format!("def f{i}(x); x.name; end\n"))
        .collect();
    let r = Repo::new(&[
        ("app/a.rb", "class A; def total; end; def name; end; end"),
        (
            "app/b.rb",
            &format!("class B; def sum(a); a.total; end\n{calls}end"),
        ),
    ]);
    r.write(&[("app/a.rb", "class A; def name; 1; end; end")]);
    let d = r.review(&["main"]);
    assert_eq!(method(&d, "A#total")["change"], "removed");
    assert_eq!(callers(&d, "A#total"), [("B#sum", false)]);
    assert_eq!(method(&d, "A#name")["callers"], json!([]));
    assert_eq!(method(&d, "A#name")["omitted"], 25);
}

#[test]
fn writes_that_skip_a_new_callback_are_found() {
    let r = Repo::new(&[
        (
            "app/order.rb",
            "class Order; validates :title; def lock; update_columns(locked: true); end; end",
        ),
        (
            "app/import.rb",
            "class Import
  def run(o); o.update_columns(
      state: 1,
      owner_id: 2); end
  def sql; Order.update_all('total = 1, state = 2'); end
  def one(o); o.update_column(:price, :state); end
  def safe(o); o.update!(state: 1); end
  def title(o); o.update_columns(title: 1); end
  def dynamic(o, h); o.update_columns(h); end
end",
        ),
    ]);
    r.write(&[(
        "app/order.rb",
        "class Order; validates :title
  WATCHED = %w[state owner_id].freeze
  after_update_commit :sync, if: -> { saved_changes.keys.intersect?(WATCHED) }
  before_save :check, if: :price_changed?
  def lock; update_columns(locked: true, at: now); end
  def sync; end
end",
    )]);
    let d = &r.review(&["main"])["callback_skips"];
    let found: Vec<_> = d["elsewhere"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["in"].as_str().unwrap(), w["matched"].clone()))
        .collect();
    assert_eq!(
        found,
        [
            ("Import#run", json!(["state", "owner_id"])),
            ("Import#sql", json!(["state"])),
            ("Import#one", json!(["price"])),
        ]
    );
    assert_eq!(d["elsewhere_with_unknown_columns"], 1);
    assert_eq!(d["in_diff"].as_array().unwrap().len(), 1);
    assert_eq!(d["in_diff"][0]["columns"], json!(["locked", "at"]));
}

#[test]
fn the_base_is_the_common_ancestor_and_the_checkout_does_not_change() {
    let r = Repo::new(&[("app/a.rb", "class A; def f; 1; end; end")]);
    r.git(&["switch", "-q", "-c", "topic"]);
    r.write(&[("app/a.rb", "class A; def f; 2; end; end")]);
    r.commit();
    r.git(&["switch", "-q", "main"]);
    r.write(&[("app/b.rb", "class B; def later; end; end")]);
    r.commit();
    let d = r.review(&["main", "--head", "topic"]);
    assert_eq!(kinds(&d), [("A#f", "changed")]);
    assert_eq!(d["head"]["commit"], r.git(&["rev-parse", "topic"]));
    assert_eq!(r.git(&["status", "--porcelain"]), "");
    assert_eq!(r.git(&["branch", "--show-current"]), "main");

    r.git(&["switch", "-q", "topic"]);
    r.write(&[("app/untracked.rb", "class U; def new_one; end; end")]);
    let d = r.review(&["main"]);
    assert_eq!(kinds(&d), [("A#f", "changed"), ("U#new_one", "added")]);
    assert_eq!(d["head"]["commit"], Value::Null);
}

#[test]
fn a_project_below_the_repository_root_and_bad_revisions() {
    let r = Repo::new(&[("shop/app/a.rb", "class A; def f; 1; end; end")]);
    r.write(&[("shop/app/a.rb", "class A; def f; 2; end; end")]);
    let d = r.review(&["HEAD", "--root", "shop"]);
    assert_eq!(kinds(&d), [("A#f", "changed")]);
    assert_eq!(d["files"][0]["path"], "app/a.rb");
    for revision in ["absent", "--output=x"] {
        let out = r
            .command(&["--root", "shop", "--", revision])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("unknown revision"));
    }
}

/// The script of the ruby-review skill adds what the index does not have: views and replaced names.
#[test]
fn the_review_skill_lists_views_and_names_that_a_change_left_behind() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins/ruby-ir/skills/ruby-review/leads.sh");
    if !script.exists() {
        return; // The published crate does not contain the plugin.
    }
    let r = Repo::new(&[
        (
            "app/action.rb",
            "class Action; def only_users?; end; def send_to; end; end",
        ),
        (
            "app/mail.rb",
            "class Mail
  def a(x); x.only_users?; end
  def b(x); x.only_users?; end
  def c(x); only_users = 1; only_users; end
end",
        ),
        ("app/sms.rb", "class Sms; def a(x); x.only_users?; end; end"),
        (
            "app/local.rb",
            "class Local; def a; old_ids = 1; old_ids; end; end",
        ),
        ("app/view.html.erb", "<%= action.send_to %>"),
    ]);
    r.write(&[
        (
            "app/action.rb",
            "class Action; def only_users?; end; def send_to(user); end; end",
        ),
        (
            "app/mail.rb",
            "class Mail
  def a(x); x.internal?; end
  def b(x); x.internal?; end
  def c(x); only_users = 1; only_users; end
end",
        ),
    ]);
    let bin = Path::new(env!("CARGO_BIN_EXE_ruby-ir")).parent().unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = Command::new("sh")
        .arg(script)
        .arg("main")
        .current_dir(r.root())
        .env("PATH", path)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("Action#send_to () -> (user)\n  app/view.html.erb:1:"));
    assert!(
        text.contains(
            "only_users?: replaced 2 times, still used 1 times\n  app/sms.rb:1: class Sms;"
        )
    );
    assert!(!text.contains("app/mail.rb"), "{text}");
    assert!(!r.root().join(".ruby-ir").exists());
}
