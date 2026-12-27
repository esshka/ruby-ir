//! Application boundary. Commands share one versioned result envelope.
mod pattern;
mod proposals;
mod realization;
mod review;
mod revision;
mod similarity;
pub use ir_analysis::design::responsibilities::simulation::Request as SimulationRequest;
pub use proposals::propose;
pub use review::review;
mod z3;
use anyhow::{Context, Result, ensure};
use ir_analysis::design::{self, Pass};
use ir_core::{Frontend, IR_VERSION, Parsed, Rejected, digest};
use ir_prism::Prism;
use ir_store::{Database, Manifest};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};
use walkdir::WalkDir;

fn sources(root: &Path) -> Result<Manifest> {
    let mut manifest = Manifest::new();
    for name in ["app", "lib"] {
        let base = root.join(name);
        if !base.try_exists()? {
            continue;
        }
        ensure!(
            base.is_dir() && !base.is_symlink(),
            "expected real directory: {}",
            base.display()
        );
        for item in WalkDir::new(&base).follow_links(false) {
            let e = item?;
            if !e.file_type().is_file()
                || e.path()
                    .extension()
                    .is_none_or(|v| v != "rb" && v != "rake")
            {
                continue;
            }
            let key = e
                .path()
                .strip_prefix(root)?
                .to_str()
                .context("non UTF-8 path")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            let bytes = fs::read(e.path()).with_context(|| key.clone())?;
            manifest.insert(key, digest(bytes));
        }
    }
    Ok(manifest)
}
pub fn index(root: &Path, db: &Path) -> Result<Value> {
    let root = root.canonicalize()?;
    ensure!(
        root.join("app").is_dir() || root.join("lib").is_dir(),
        "expected app/ or lib/ in project"
    );
    let mut worker = Prism::start()?;
    index_with(&root, db, &mut worker)
}
fn index_with(root: &Path, db: &Path, worker: &mut dyn Frontend) -> Result<Value> {
    let identity = root.to_str().context("non UTF-8 project root")?;
    let fp = worker.fingerprint().to_owned();
    if let Some(p) = db.parent() {
        fs::create_dir_all(p)?
    }
    let mut store = Database::open(db, true)?;
    let (update, old) = store.begin(identity, &fp)?;
    let current = sources(root)?;
    let snapshot = digest(serde_json::to_vec(&(IR_VERSION, &fp, &current))?);
    let mut parsed = 0;
    let mut deleted = 0;
    for path in old.keys().filter(|p| !current.contains_key(*p)) {
        update.delete(path)?;
        deleted += 1;
    }
    for (path, sha) in &current {
        if old.get(path) == Some(sha) {
            continue;
        }
        let bytes = fs::read(root.join(path)).with_context(|| path.clone())?;
        ensure!(digest(&bytes) == *sha, "file changed while indexing {path}");
        let output = lower(worker, path, bytes).with_context(|| format!("lower {path}"))?;
        update.replace(path, sha, &output)?;
        parsed += 1;
    }
    ensure!(
        sources(root)? == current,
        "working tree changed during scan; transaction rolled back"
    );
    let skipped = update.skipped()?;
    update.commit(&snapshot)?;
    Ok(envelope(
        &snapshot,
        json!({"files":current.len(),"parsed":parsed,"reused":current.len()-parsed,"deleted":deleted,"skipped":skipped}),
    ))
}
// A template or a legacy encoding must not block the rest of the project. A
// dead worker or an invalid arena still stops the run.
fn lower(worker: &mut dyn Frontend, path: &str, bytes: Vec<u8>) -> Result<Parsed> {
    let parsed = match String::from_utf8(bytes) {
        Ok(text) => worker.parse(path, &text),
        Err(_) => Err(Rejected("source is not valid UTF-8".into()).into()),
    };
    parsed.or_else(|e| Ok(Parsed::skipped(&e.downcast::<Rejected>()?)))
}
fn envelope(snapshot: &str, data: Value) -> Value {
    json!({"api":1,"ir_version":IR_VERSION,"snapshot":snapshot,"analysis_version":ir_analysis::ANALYSIS_VERSION,"data":data})
}
pub enum Query<'a> {
    Stats,
    Propose(&'a str, Option<&'a str>, Option<&'a str>),
    Diagnostics,
    Explain(&'a str),
    Architecture(&'a str),
    Responsibilities(&'a str),
    Abstractions(&'a str),
    Realize(&'a str, Option<&'a str>, Option<usize>),
    Pattern(&'a str, Option<&'a str>, Option<usize>),
    SimilarAbstractions(&'a str, Option<usize>, u8),
    Assignments(&'a str),
    Simulate(&'a str, SimulationRequest<'a>),
    Ir(&'a str),
    Bindings(&'a str),
    Flow(&'a str),
    BlockFlow(&'a str),
    Provenance(&'a str, u8),
    Effects(&'a str),
    Simplify(&'a str),
    Invariants(&'a str),
    Verify(&'a str, u8, bool),
    Sites(&'a str),
}
pub fn query(db: &Path, q: Query<'_>) -> Result<Value> {
    query_inner(db, None, q)
}

/// Check the root inside the very transaction used to serve the query.
pub fn query_project(db: &Path, root: &Path, q: Query<'_>) -> Result<Value> {
    query_inner(db, Some(root), q)
}

fn query_inner(db: &Path, root: Option<&Path>, q: Query<'_>) -> Result<Value> {
    let mut store = Database::open(db, false)?;
    let view = store.view()?;
    if let Some(root) = root {
        ensure!(
            Path::new(&view.root) == root,
            "index belongs to another root"
        );
    }
    let data = match q {
        Query::Propose(symbol, target, stable) => {
            return proposals::from_view(&view, symbol, target, stable);
        }
        Query::Stats => view.stats()?,
        Query::Realize(left, right, candidate) => {
            realization::query(&view, left, right, candidate)?
        }
        Query::Pattern(left, right, candidate) => pattern::query(&view, left, right, candidate)?,
        Query::SimilarAbstractions(symbol, candidate, limit) => {
            similarity::search(&view, symbol, candidate, limit)?
        }
        Query::Diagnostics => json!(view.diagnostics()?),
        Query::Sites(name) => {
            json!({"selector":name,"resolution":"spelling_only","sites":view.sites(name)?})
        }
        Query::Effects(symbol)
        | Query::Simplify(symbol)
        | Query::Invariants(symbol)
        | Query::Verify(symbol, _, _)
        | Query::Ir(symbol)
        | Query::Bindings(symbol)
        | Query::Simulate(symbol, _)
        | Query::Abstractions(symbol)
        | Query::Assignments(symbol)
        | Query::Responsibilities(symbol)
        | Query::Architecture(symbol)
        | Query::Explain(symbol)
        | Query::Provenance(symbol, _)
        | Query::BlockFlow(symbol)
        | Query::Flow(symbol) => {
            let hits = view.find(symbol)?;
            let status = match hits.len() {
                0 => "missing",
                1 => "unique",
                _ => "ambiguous",
            };
            let inventory = if matches!(
                q,
                Query::Abstractions(_) | Query::Assignments(_) | Query::Simulate(..)
            ) && !hits.is_empty()
            {
                Some(design::responsibilities::assignment::Inventory::new(
                    view.names().symbol_counts()?,
                ))
            } else {
                None
            };
            let mut defs = vec![];
            for hit in &hits {
                let m = &hit.method;
                let mut result = json!({"key":hit.key(),"path":hit.path,"sha256":hit.sha256,"span":m.span,"limitation":m.limitation});
                if let Some(index) = &inventory {
                    let catalog = effect_catalog(&view, m)?;
                    if let Query::Abstractions(_) = q {
                        result["abstractions"] =
                            design::responsibilities::abstractions::discover(m, &catalog, index);
                    } else if let Query::Simulate(_, request) = q {
                        result["simulation"] = design::responsibilities::simulation::evaluate(
                            m, &catalog, index, request,
                        );
                    } else {
                        result["assignments"] =
                            design::responsibilities::assignment::evaluate(m, &catalog, index);
                    }
                } else if matches!(q, Query::Responsibilities(_)) {
                    result["responsibilities"] =
                        design::responsibilities::discover(m, &effect_catalog(&view, m)?);
                } else if matches!(q, Query::Architecture(_)) {
                    let metrics = design::architecture::measure(m);
                    let regions = design::architecture::regions(m);
                    result["architecture"] = json!({"method":metrics,
                        "costs":design::architecture::Costs::new(&metrics,None),
                        "extraction_limitation":regions.as_ref().err(),"regions":regions.unwrap_or_default()});
                } else if let Query::Verify(_, steps, export) = q {
                    let mut solver = z3::Z3::new(export);
                    result["verification"] =
                        design::verify::verify(m, &effect_catalog(&view, m)?, steps, &mut solver);
                    if let Some(script) = solver.into_transcript() {
                        result["verification"]["smt2"] = json!(script);
                    }
                } else if matches!(
                    q,
                    Query::Effects(_) | Query::Simplify(_) | Query::Invariants(_)
                ) {
                    let (key, pass) = match q {
                        Query::Effects(_) => ("effects", Pass::Effects),
                        Query::Simplify(_) => ("simplify", Pass::Simplify),
                        _ => ("invariants", Pass::Invariants),
                    };
                    result[key] = design::inspect(m, pass, effect_catalog(&view, m)?);
                } else if matches!(q, Query::Ir(_)) {
                    result["arena"] = json!(m.arena);
                    result["sites"] = json!(m.sites);
                } else if let Query::Provenance(_, iterations) = q {
                    result["provenance"] = json!(ir_analysis::provenance(m, iterations));
                } else if matches!(q, Query::BlockFlow(_)) {
                    result["block_flow"] = json!(ir_analysis::block_flow(m));
                } else if matches!(q, Query::Bindings(_)) {
                    result["bindings"] = json!(ir_analysis::bindings(&m.arena));
                    result["scopes"] = json!(m.arena.scopes);
                } else if matches!(q, Query::Explain(_)) {
                    let mut cache = BTreeMap::new();
                    let mut calls = Vec::new();
                    for site in &m.sites {
                        let key = ir_analysis::lexical_target(m, site);
                        let mut call = json!(site);
                        if let Some(symbol) = key {
                            let matches = if let Some(v) = cache.get(&symbol) {
                                v
                            } else {
                                let defs:Vec<_>=view.find(&symbol.0)?.iter().map(|hit|json!({
                                    "key":hit.key(),"path":hit.path,"line":hit.method.span.line
                                })).collect();
                                cache.entry(symbol.clone()).or_insert(defs)
                            };
                            call["lookup"] = json!({"kind":"same_owner_candidate","symbol":symbol,"matches":matches});
                        } else {
                            call["lookup"] = json!({"kind":"unknown_receiver"});
                        }
                        calls.push(call);
                    }
                    result["calls"] = json!(calls);
                } else {
                    result["flow"] = json!(ir_analysis::flow(m));
                }
                defs.push(result);
            }
            json!({"symbol":symbol,"status":status,"definitions":defs})
        }
    };
    Ok(envelope(&view.snapshot, data))
}

// Resolve only candidate definitions in the current read transaction.
fn effect_catalog(view: &ir_store::View<'_>, m: &ir_core::Method) -> Result<design::Catalog> {
    use std::collections::BTreeSet;
    let mut catalog = design::Catalog::default();
    let mut pending = BTreeSet::new();
    for (i, name) in design::repeated_selectors(m).iter().enumerate() {
        if i >= 8 {
            catalog.truncated = true;
            break;
        }
        let keys = view.names().instance_symbols(name, 9)?;
        catalog.truncated |= keys.len() > 8;
        pending.extend(keys.into_iter().take(8));
    }
    pending.extend(design::summarize(m).lexical_dependencies);
    for depth in 0..=1 {
        for symbol in std::mem::take(&mut pending) {
            if catalog.candidates.contains_key(&symbol) {
                continue;
            }
            if catalog.candidates.len() >= 48 {
                catalog.truncated = true;
                return Ok(catalog);
            }
            let mut candidates = vec![];
            let defs = view.find(&symbol)?;
            catalog.truncated |= defs.len() > 8;
            for hit in defs.into_iter().take(8) {
                let summary = design::summarize(&hit.method);
                if depth == 0 {
                    pending.extend(summary.lexical_dependencies.iter().cloned());
                }
                candidates.push(design::Candidate {
                    key: hit.key(),
                    symbol: symbol.clone(),
                    line: hit.method.span.line,
                    summary,
                });
            }
            catalog.candidates.insert(symbol, candidates);
        }
    }
    let deeper: BTreeSet<_> = catalog
        .candidates
        .values()
        .flatten()
        .flat_map(|c| &c.summary.lexical_dependencies)
        .filter(|s| !catalog.candidates.contains_key(*s))
        .cloned()
        .collect();
    for symbol in deeper {
        if !view.find(&symbol)?.is_empty() {
            catalog.unresolved.insert(symbol);
        }
    }
    Ok(catalog)
}

/// Compare two committed definitions; no application code or parser runs here.
pub fn compare(
    db: &Path,
    against: &Path,
    symbol: &str,
    helper: Option<&str>,
    stable_read: Option<&str>,
    smt: bool,
) -> Result<Value> {
    let mut old = Database::open(db, false)?;
    let mut new = Database::open(against, false)?;
    let before = old.view()?;
    let after = new.view()?;
    let left = before.find(symbol)?;
    let right = after.find(symbol)?;
    let helpers = match helper {
        Some(h) => after.find(h)?,
        None => vec![],
    };
    let mut data = json!({"symbol":symbol,"against_snapshot":after.snapshot,
        "before_keys":left.iter().map(|x|x.key()).collect::<Vec<_>>(),
        "after_keys":right.iter().map(|x|x.key()).collect::<Vec<_>>(),
        "helper":helper,"helper_keys":helpers.iter().map(|x|x.key()).collect::<Vec<_>>()});
    let mut solver = z3::Z3::new(smt);
    data["comparison"] = match (left.as_slice(), right.as_slice()) {
        ([_], [_]) if helper.is_some() && helpers.len() != 1 => {
            json!({"status":"unknown","reason":"expected_unique_helper"})
        }
        ([a], [b]) => design::compare::compare(
            &a.method,
            &b.method,
            helpers.first().map(|v| &v.method),
            stable_read,
            &mut solver,
        ),
        _ => json!({"status":"unknown","reason":"expected_unique_definitions"}),
    };
    if let ([a], [b]) = (left.as_slice(), right.as_slice())
        && (helper.is_none() || helpers.len() == 1)
    {
        data["architecture"] =
            design::architecture::delta(&a.method, &b.method, helpers.first().map(|v| &v.method)).1;
    }
    // Verification is a separate proof. Only its proven profiles can be
    // transferred, and only under the comparison's own preconditions.
    let source_proof = if let [a] = left.as_slice()
        && matches!(
            data["comparison"]["status"].as_str(),
            Some("equivalent_in_model" | "conditional")
        ) {
        Some(design::verify::verify(
            &a.method,
            &effect_catalog(&before, &a.method)?,
            3,
            &mut z3::Z3::default(),
        ))
    } else {
        None
    };
    data["safety"] = design::compare::assess(&data["comparison"], source_proof.as_ref());
    if let Some(log) = solver.into_transcript() {
        data["comparison"]["smt2"] = json!(log);
    }
    Ok(envelope(&before.snapshot, data))
}
