use ir_core::{Parsed, digest};
use ir_store::Database;
use rusqlite::Connection;

#[test]
fn one_view_never_mixes_commits_and_parser_changes_invalidate() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut writer = Database::open(&path, true).unwrap();
    let (tx, _) = writer.begin("root", "parserA").unwrap();
    tx.replace(
        "app/a.rb",
        &digest("def f; end"),
        &Parsed {
            methods: vec![],
            constants: vec![],
            mentions: vec![],
            diagnostics: vec![],
        },
    )
    .unwrap();
    tx.commit("one").unwrap();
    let mut reader = Database::open(&path, false).unwrap();
    let view = reader.view().unwrap();
    let (next, prior) = writer.begin("root", "parserB").unwrap();
    assert!(prior.is_empty());
    next.commit("two").unwrap();
    assert_eq!(view.snapshot, "one");
    assert_eq!(view.stats().unwrap()["files"], 1);
    drop(view);
    assert_eq!(reader.view().unwrap().snapshot, "two");
    assert_eq!(reader.view().unwrap().stats().unwrap()["files"], 0);
    assert!(writer.begin("another", "parserB").is_err());
}

#[test]
fn foreign_schema_and_newer_schema_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE private(x); INSERT INTO private VALUES(7);")
        .unwrap();
    assert!(Database::open(&path, true).is_err());
    assert_eq!(
        db.query_row("SELECT x FROM private", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        7
    );
    let other = dir.path().join("newer");
    drop(Database::open(&other, true).unwrap());
    let future = Connection::open(&other).unwrap();
    future.pragma_update(None, "user_version", 99).unwrap();
    assert!(Database::open(&other, true).is_err());
    assert!(Database::open(&other, false).is_err());
}

#[test]
fn first_schema_is_upgraded_and_then_parsed_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    drop(Database::open(&path, true).unwrap());
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "DROP TABLE constants; DROP TABLE mentions; PRAGMA user_version = 1;
        INSERT INTO files VALUES ('app/a.rb', hex(zeroblob(32)), '[]');
        INSERT INTO meta VALUES (1, 'root', 'parser', 2, 'old');",
    )
    .unwrap();
    assert!(Database::open(&path, false).is_err());
    let mut writer = Database::open(&path, true).unwrap();
    let (tx, reusable) = writer.begin("root", "parser").unwrap();
    assert!(reusable.is_empty());
    tx.commit("new").unwrap();
    assert!(!writer.view().unwrap().names().constant_in_use("A").unwrap());
}

#[test]
fn old_payload_is_never_read_and_rebuild_is_atomic() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut writer = Database::open(&path, true).unwrap();
    let (tx, _) = writer.begin("root", "parser").unwrap();
    tx.replace(
        "app/a.rb",
        &digest("src"),
        &Parsed {
            methods: vec![],
            constants: vec![],
            mentions: vec![],
            diagnostics: vec![],
        },
    )
    .unwrap();
    tx.commit("old").unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE meta SET ir_version=1", []).unwrap();
    assert!(writer.view().is_err());
    let (tx, old) = writer.begin("root", "parser").unwrap();
    assert!(old.is_empty());
    drop(tx);
    assert_eq!(
        db.query_row("SELECT count(*) FROM files", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        1
    );
    let (tx, _) = writer.begin("root", "parser").unwrap();
    tx.commit("new").unwrap();
    assert_eq!(writer.view().unwrap().stats().unwrap()["files"], 0);
}
