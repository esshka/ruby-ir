//! One SQLite file per project. No persisted derived facts or reference to the application DB.
use anyhow::{Context, Result, ensure};
use ir_core::{IR_VERSION, Located, Mention, MentionKind, Parsed, SKIPPED};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior, params,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

pub const SCHEMA_VERSION: i32 = 3;
const APP: i32 = 1380075858;
pub struct Database(Connection);
pub struct Update<'a> {
    tx: Transaction<'a>,
    root: String,
    fp: String,
}
pub struct View<'a> {
    tx: Transaction<'a>,
    pub snapshot: String,
    pub root: String,
}
/// Spelling lookups that do not load method payloads.
pub struct Names<'a>(&'a Connection);
pub type Manifest = BTreeMap<String, String>;
/// One place that uses a name. A spelling match does not prove dispatch.
#[derive(Debug, Serialize)]
pub struct Usage {
    #[serde(rename = "in")]
    pub within: String,
    pub path: String,
    pub line: usize,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver: Option<String>,
    /// Set for a symbol: the call that takes it, for example `after_commit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}
pub struct File {
    pub methods: Vec<Located>,
    pub mentions: Vec<Mention>,
    pub notes: Vec<String>,
}
const USAGES: &str = "SELECT within,path,line,name,receiver,via FROM (
    SELECT m.symbol within,m.path path,c.line line,c.name name,c.receiver receiver,NULL via
    FROM calls c JOIN methods m ON c.method_id=m.id
    UNION ALL SELECT within,path,line,name,receiver,via FROM mentions WHERE kind<>'string')";
const KINDS: [(MentionKind, &str); 3] = [
    (MentionKind::Send, "send"),
    (MentionKind::Symbol, "symbol"),
    (MentionKind::String, "string"),
];

/// Expects the columns path, sha256 and payload.
fn located(row: &Row<'_>) -> Result<Located> {
    let method: ir_core::Method = serde_json::from_str(&row.get::<_, String>(2)?)?;
    method.validate()?;
    Ok(Located {
        path: row.get(0)?,
        sha256: row.get(1)?,
        method,
    })
}

fn version(c: &Connection) -> Result<(i32, i32)> {
    let app = c.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let ver = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok((app, ver))
}
fn check(c: &Connection) -> Result<()> {
    ensure!(
        version(c)? == (APP, SCHEMA_VERSION),
        "not a compatible ruby-ir index; run `ruby-ir index` or select a fresh --db"
    );
    Ok(())
}
impl Database {
    pub fn open(path: &Path, write: bool) -> Result<Self> {
        let mut db = if write {
            Connection::open(path)?
        } else {
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?
        };
        db.busy_timeout(Duration::from_secs(10))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
        if write {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let empty:bool=tx.query_row("SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema) AND (SELECT user_version FROM pragma_user_version)=0 AND (SELECT application_id FROM pragma_application_id)=0",[],|r|r.get(0))?;
            if empty {
                tx.execute_batch(include_str!("schema.sql"))?
            }
            if version(&tx)? == (APP, 1) {
                // The new IR version makes `begin` parse every file again, which fills the table.
                tx.execute_batch(include_str!("constants.sql"))?
            }
            if version(&tx)? == (APP, 2) {
                tx.execute_batch(include_str!("mentions.sql"))?
            }
            check(&tx)?;
            tx.commit()?;
            db.pragma_update(None, "journal_mode", "WAL")?;
        } else {
            // Some SQLite builds cannot recreate missing WAL sidecars on a
            // read-only handle. Never create the database or run migrations here.
            match check(&db) {
                Err(err)
                    if err
                        .downcast_ref::<rusqlite::Error>()
                        .and_then(|e| e.sqlite_error_code())
                        == Some(rusqlite::ErrorCode::CannotOpen) =>
                {
                    db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                    db.busy_timeout(Duration::from_secs(10))?;
                    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
                    check(&db)?;
                }
                other => other?,
            }
        }
        Ok(Self(db))
    }
    pub fn begin(&mut self, root: &str, fp: &str) -> Result<(Update<'_>, Manifest)> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior: Option<(String, String, u32)> = tx
            .query_row("SELECT root,fingerprint,ir_version FROM meta", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        if let Some((r, old, v)) = prior {
            ensure!(root == r, "index belongs to another root");
            if old != fp || v != IR_VERSION {
                tx.execute("DELETE FROM files", [])?;
            }
        }
        let manifest = tx
            .prepare("SELECT path,sha256 FROM files")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok((
            Update {
                tx,
                root: root.into(),
                fp: fp.into(),
            },
            manifest,
        ))
    }
    pub fn view(&mut self) -> Result<View<'_>> {
        let tx = self.0.transaction()?;
        let (snapshot, root, ver): (String, String, u32) = tx
            .query_row("SELECT snapshot,root,ir_version FROM meta", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .context("no committed index")?;
        ensure!(ver == IR_VERSION, "unsupported IR format; reindex first");
        Ok(View { tx, snapshot, root })
    }
}
impl Update<'_> {
    pub fn delete(&self, path: &str) -> Result<()> {
        self.tx.execute("DELETE FROM files WHERE path=?1", [path])?;
        Ok(())
    }
    pub fn replace(&self, path: &str, hash: &str, parsed: &Parsed) -> Result<()> {
        self.delete(path)?;
        self.tx.execute(
            "INSERT INTO files VALUES (?1,?2,?3)",
            params![path, hash, serde_json::to_string(&parsed.diagnostics)?],
        )?;
        let mut constant = self
            .tx
            .prepare_cached("INSERT INTO constants VALUES (?,?)")?;
        for name in &parsed.constants {
            constant.execute(params![path, name])?;
        }
        let mut mention = self
            .tx
            .prepare_cached("INSERT INTO mentions VALUES (?,?,?,?,?,?,?,?)")?;
        for (i, m) in parsed.mentions.iter().enumerate() {
            let kind = KINDS.iter().find(|k| k.0 == m.kind).map(|k| k.1);
            mention.execute(params![
                path, i, kind, m.within, m.name, m.receiver, m.via, m.line
            ])?;
        }
        let mut method=self.tx.prepare_cached("INSERT INTO methods(path,symbol,start_byte,line,limitation,payload) VALUES (?,?,?,?,?,?)")?;
        let mut site = self
            .tx
            .prepare_cached("INSERT INTO calls VALUES (?,?,?,?,?)")?;
        for m in &parsed.methods {
            method.execute(params![
                path,
                m.symbol.0,
                m.span.start,
                m.span.line,
                m.limitation,
                serde_json::to_string(m)?
            ])?;
            let id = self.tx.last_insert_rowid();
            for (i, s) in m.sites.iter().enumerate() {
                site.execute(params![id, i, s.name, s.span.line, s.receiver])?;
            }
        }
        Ok(())
    }
    /// Files that are in the snapshot without any definitions.
    pub fn skipped(&self) -> Result<usize> {
        Ok(self.tx.query_row(
            "SELECT count(*) FROM files WHERE diagnostics LIKE '[\"' || ?1 || '%'",
            [SKIPPED],
            |r| r.get(0),
        )?)
    }
    pub fn commit(self, snapshot: &str) -> Result<()> {
        self.tx.execute(
            "INSERT OR REPLACE INTO meta VALUES (1,?,?,?,?)",
            params![self.root, self.fp, IR_VERSION, snapshot],
        )?;
        self.tx.commit()?;
        Ok(())
    }
}
impl View<'_> {
    pub fn names(&self) -> Names<'_> {
        Names(&self.tx)
    }
    pub fn stats(&self) -> Result<Value> {
        Ok(self.tx.query_row("SELECT fingerprint,(SELECT count(*) FROM files),(SELECT count(*) FROM methods),(SELECT count(*) FROM calls),(SELECT count(*) FROM methods WHERE limitation IS NOT NULL),(SELECT count(*) FROM files WHERE diagnostics!='[]') FROM meta",[],|r|Ok(json!({
    "frontend":r.get::<_,String>(0)?,"files":r.get::<_,usize>(1)?,"methods":r.get::<_,usize>(2)?,"call_sites":r.get::<_,usize>(3)?,"limited_bodies":r.get::<_,usize>(4)?,"files_with_notes":r.get::<_,usize>(5)?,"storage_schema":SCHEMA_VERSION,"ir_schema":IR_VERSION
    })))?)
    }
    pub fn find(&self, symbol: &str) -> Result<Vec<Located>> {
        let mut stmt=self.tx.prepare("SELECT path,sha256,payload FROM methods JOIN files USING(path) WHERE symbol=? ORDER BY path,start_byte")?;
        let mut rows = stmt.query([symbol])?;
        let mut result = vec![];
        while let Some(r) = rows.next()? {
            result.push(located(r)?)
        }
        Ok(result)
    }
    /// Stream validated definitions from this read transaction, in stable order.
    /// Exclude the queried symbol, including reopened definitions of that symbol.
    pub fn visit_others(
        &self,
        symbol: &str,
        mut visit: impl FnMut(Located) -> Result<()>,
    ) -> Result<()> {
        let mut stmt = self.tx.prepare(
            "SELECT path,sha256,payload FROM methods JOIN files USING(path)
            WHERE symbol <> ?1 ORDER BY symbol,path,start_byte",
        )?;
        let mut rows = stmt.query([symbol])?;
        while let Some(row) = rows.next()? {
            visit(located(row)?)?;
        }
        Ok(())
    }

    pub fn sites(&self, name: &str) -> Result<Vec<Value>> {
        let mut stmt=self.tx.prepare("SELECT within,path,line,receiver,ordinal,sha256 FROM (
            SELECT m.symbol within,m.path path,c.line line,c.receiver receiver,c.ordinal ordinal,m.start_byte start
            FROM calls c JOIN methods m ON c.method_id=m.id WHERE c.name=?1
            UNION ALL SELECT within,path,line,receiver,ordinal,-1 FROM mentions WHERE name=?1 AND kind='send'
            ) JOIN files USING(path) ORDER BY path,start,ordinal")?;
        let data=stmt.query_map([name],|r|Ok(json!({"in":r.get::<_,String>(0)?,"path":r.get::<_,String>(1)?,"line":r.get::<_,usize>(2)?,"receiver":r.get::<_,Option<String>>(3)?,"ordinal":r.get::<_,usize>(4)?,"sha256":r.get::<_,String>(5)?})))?.collect::<rusqlite::Result<_>>()?;
        Ok(data)
    }
    pub fn manifest(&self) -> Result<Manifest> {
        let mut stmt = self.tx.prepare("SELECT path,sha256 FROM files")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// Everything recorded for one path. An unknown path has no records.
    pub fn file(&self, path: &str) -> Result<File> {
        let mut stmt = self.tx.prepare_cached(
            "SELECT path,sha256,payload FROM methods JOIN files USING(path) WHERE path=? ORDER BY start_byte",
        )?;
        let mut rows = stmt.query([path])?;
        let mut methods = vec![];
        while let Some(r) = rows.next()? {
            methods.push(located(r)?)
        }
        let mut stmt = self.tx.prepare_cached(
            "SELECT kind,within,name,receiver,via,line FROM mentions WHERE path=? ORDER BY ordinal",
        )?;
        let mut rows = stmt.query([path])?;
        let mut mentions = vec![];
        while let Some(r) = rows.next()? {
            let kind: String = r.get(0)?;
            mentions.push(Mention {
                kind: KINDS
                    .iter()
                    .find(|k| k.1 == kind)
                    .context("unknown mention kind")?
                    .0,
                within: r.get(1)?,
                name: r.get(2)?,
                receiver: r.get(3)?,
                via: r.get(4)?,
                line: r.get(5)?,
            })
        }
        let notes: Option<String> = self
            .tx
            .query_row("SELECT diagnostics FROM files WHERE path=?", [path], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(File {
            methods,
            mentions,
            notes: notes.map_or(Ok(vec![]), |n| serde_json::from_str(&n))?,
        })
    }
    fn usages_where(&self, condition: &str, value: &str) -> Result<Vec<Usage>> {
        let sql = format!("{USAGES} WHERE {condition} ORDER BY path,line,name");
        let mut stmt = self.tx.prepare_cached(&sql)?;
        let rows = stmt.query_map([value], |r| {
            Ok(Usage {
                within: r.get(0)?,
                path: r.get(1)?,
                line: r.get(2)?,
                name: r.get(3)?,
                receiver: r.get(4)?,
                via: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// Sends of this name, and symbols that spell it.
    pub fn usages(&self, name: &str) -> Result<Vec<Usage>> {
        self.usages_where("name=?1", name)
    }
    /// Sends to a constant with this last segment.
    pub fn constant_usages(&self, segment: &str) -> Result<Vec<Usage>> {
        self.usages_where(
            "receiver=?1 OR substr(receiver,-length(?1)-2)='::'||?1",
            segment,
        )
    }
    pub fn constants(&self) -> Result<BTreeSet<String>> {
        let mut stmt = self.tx.prepare("SELECT name FROM constants")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// Definitions with at least one send of these names.
    pub fn sending(&self, names: &[&str]) -> Result<Vec<Located>> {
        let mut stmt = self.tx.prepare(
            "SELECT path,sha256,payload FROM methods JOIN files USING(path) WHERE id IN (
                SELECT method_id FROM calls WHERE name IN (SELECT value FROM json_each(?)))
            ORDER BY path,start_byte",
        )?;
        let mut rows = stmt.query([json!(names).to_string()])?;
        let mut result = vec![];
        while let Some(r) = rows.next()? {
            result.push(located(r)?)
        }
        Ok(result)
    }
    pub fn diagnostics(&self) -> Result<Vec<Value>> {
        let mut q = self
            .tx
            .prepare("SELECT path,diagnostics FROM files WHERE diagnostics!='[]' ORDER BY path")?;
        let mut rows = q.query([])?;
        let mut result = vec![];
        while let Some(r) = rows.next()? {
            let notes: Vec<String> = serde_json::from_str(&r.get::<_, String>(1)?)?;
            result.push(json!({"path":r.get::<_,String>(0)?,"notes":notes}));
        }
        Ok(result)
    }
}
impl Names<'_> {
    /// A spelling inventory from the same snapshot as the method payloads.
    pub fn symbol_counts(&self) -> Result<BTreeMap<String, usize>> {
        let mut stmt = self
            .0
            .prepare("SELECT symbol, count(*) FROM methods GROUP BY symbol ORDER BY symbol")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Selector matches are candidates only. The caller detects truncation.
    pub fn instance_symbols(&self, selector: &str, limit: usize) -> Result<Vec<String>> {
        let mut stmt = self.0.prepare(
            "SELECT DISTINCT symbol FROM methods
            WHERE substr(symbol, -length(?1)-1) = '#' || ?1 ORDER BY symbol LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![selector, limit], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// Ruby can find a constant through any enclosing module or ancestor. The
    /// index cannot resolve ancestors, so each definition with this last segment counts.
    pub fn constant_in_use(&self, name: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM constants
            WHERE name = ?1 OR substr(name, -length(?1)-2) = '::' || ?1)",
            [name],
            |r| r.get(0),
        )?)
    }
    /// A call without an indexed definition can still reach an accessor or a macro.
    pub fn selector_in_use(&self, name: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM methods WHERE substr(symbol, -length(?1)-1) IN ('#' || ?1, '.' || ?1))
            OR EXISTS(SELECT 1 FROM calls WHERE name = ?1)",
            [name],
            |r| r.get(0),
        )?)
    }
}
