//! Generate in memory, parse again, compare, then rank. No writes to source or index.
use super::{effect_catalog, envelope, z3};
use anyhow::{Context, Result, ensure};
use ir_analysis::design::{self, architecture as arch};
use ir_core::{Frontend, Located, Method, digest};
use ir_prism::Prism;
use ir_store::View;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Component, Path},
};

fn helper_file(class: &str) -> String {
    let mut name = String::new();
    let bytes = class.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0
            && b.is_ascii_uppercase()
            && (!bytes[i - 1].is_ascii_uppercase()
                || bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase))
        {
            name.push('_');
        }
        name.push(b.to_ascii_lowercase() as char);
    }
    format!("app/models/{name}.rb")
}

pub(super) fn source(root: &Path, hit: &Located) -> Result<String> {
    let path = Path::new(&hit.path);
    ensure!(
        path.components().all(|c| matches!(c, Component::Normal(_)))
            && (path.starts_with("app") || path.starts_with("lib"))
            && hit
                .path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b)),
        "unsupported_patch_path"
    );
    let file = root.join(path).canonicalize()?;
    ensure!(
        file.starts_with(root) && file == root.join(path),
        "unsafe_source_path"
    );
    let text = fs::read_to_string(file)?;
    ensure!(
        digest(&text) == hit.sha256,
        "stale_source: reindex before generating a proposal"
    );
    ensure!(
        text.ends_with('\n') && !text.contains('\r'),
        "expected_lf_source"
    );
    Ok(text)
}

struct Edit<'a> {
    path: &'a str,
    helper_path: &'a str,
    prefix: &'a str,
    old: &'a str,
    suffix: &'a str,
    indent: &'a str,
}
impl<'a> Edit<'a> {
    fn new(
        hit: &'a Located,
        text: &'a str,
        region: &arch::Region,
        helper_path: &'a str,
    ) -> Result<Self> {
        let span = region.span;
        let old = text
            .get(span.start..span.end)
            .context("invalid_region_span")?;
        let (prefix, indent) = text[..span.start]
            .rsplit_once('\n')
            .context("expected_standalone_branch")?;
        let suffix = &text[span.end..];
        ensure!(
            indent.trim().is_empty()
                && suffix.starts_with('\n')
                && old.starts_with("if ")
                && old.ends_with("end")
                && !old.contains('#'),
            "expected_uncommented_standalone_if"
        );
        Ok(Self {
            path: &hit.path,
            helper_path,
            prefix: &text[..prefix.len() + 1],
            old: &text[prefix.len() + 1..span.end],
            suffix,
            indent,
        })
    }
    fn replace(&self, v: &arch::Variant) -> String {
        format!(
            "{}{}{}{}",
            self.prefix, self.indent, v.replacement, self.suffix
        )
    }
    fn patch(&self, v: &arch::Variant) -> String {
        let context: Vec<_> = self.prefix.lines().rev().take(3).collect();
        let following: Vec<_> = self.suffix[1..].lines().take(3).collect();
        let start = self.prefix.lines().count() + 1 - context.len();
        let same = context.len() + following.len();
        let path = self.path;
        let new = self.helper_path;
        let mut s = format!(
            "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -{start},{} +{start},{} @@\n",
            same + self.old.lines().count(),
            same + 1
        );
        for line in context.iter().rev() {
            s.push_str(&format!(" {line}\n"));
        }
        for line in self.old.lines() {
            s.push_str(&format!("-{line}\n"));
        }
        s.push_str(&format!("+{}{}\n", self.indent, v.replacement));
        for line in following {
            s.push_str(&format!(" {line}\n"));
        }
        s.push_str(&format!("diff --git a/{new} b/{new}\nnew file mode 100644\n--- /dev/null\n+++ b/{new}\n@@ -0,0 +1,{} @@\n",v.helper.lines().count()));
        for line in v.helper.lines() {
            s.push_str(&format!("+{line}\n"));
        }
        s
    }
}

fn parse_one(worker: &mut Prism, path: &str, text: &str, symbol: &str) -> Result<Method> {
    let mut matches = worker
        .parse(path, text)?
        .methods
        .into_iter()
        .filter(|m| m.symbol.0 == symbol);
    let m = matches.next().context("generated_definition_missing")?;
    ensure!(matches.next().is_none(), "generated_definition_ambiguous");
    Ok(m)
}

pub fn propose(
    db: &Path,
    symbol: &str,
    target: Option<&str>,
    stable_read: Option<&str>,
) -> Result<Value> {
    super::query(db, super::Query::Propose(symbol, target, stable_read))
}

pub(super) fn from_view(
    view: &View<'_>,
    symbol: &str,
    target: Option<&str>,
    stable_read: Option<&str>,
) -> Result<Value> {
    let hits = view.find(symbol)?;
    let skip = |reason: &str| {
        Ok(envelope(
            &view.snapshot,
            json!({"symbol":symbol,"status":"skipped","reason":reason,"proposals":[]}),
        ))
    };
    let [hit] = hits.as_slice() else {
        return skip("expected_unique_definition");
    };
    let m = &hit.method;
    let regions = match arch::regions(m) {
        Ok(v) => v,
        Err(reason) => return skip(reason),
    };
    let [region] = regions.as_slice() else {
        return skip("ambiguous_extraction_region");
    };
    let (class, method) = arch::helper_name(m, target, region).map_err(anyhow::Error::msg)?;
    let helper = format!("{class}.{method}");
    let helper_path = helper_file(&class);
    let root = Path::new(&view.root).canonicalize()?;
    let text = source(&root, hit)?;
    if view.names().constant_in_use(&class)? || root.join(&helper_path).try_exists()? {
        return skip("helper_already_exists");
    }
    // The helper relies on autoloading below app/.
    if !root.join("app").is_dir() {
        return skip("expected_app_directory");
    }
    if stable_read.is_some_and(|s| s != region.selector) {
        return skip("stable_read_does_not_match_region");
    }
    let edit = match Edit::new(hit, &text, region, &helper_path) {
        Ok(edit) => edit,
        Err(e) => return skip(&e.to_string()),
    };
    let variants = arch::render(m, region, &class, &method).map_err(anyhow::Error::msg)?;
    let mut worker = Prism::start()?;
    ensure!(
        view.stats()?["frontend"] == worker.fingerprint(),
        "frontend_changed: reindex with the current Prism worker"
    );
    let catalog = effect_catalog(view, m)?;
    let discovery = design::responsibilities::discover(m, &catalog);
    let boundary = discovery["boundaries"].as_array().and_then(|items| {
        items.iter().find(|b| {
            b["roots"] == json!([region.root])
                && b["output"] == region.output.0
                && b["value"] == region.merged.0
        })
    });
    let original = design::verify::verify(m, &catalog, 3, &mut z3::Z3::default());
    let mut proposals = vec![];
    let mut entries = vec![];
    for v in variants {
        let changed = edit.replace(&v);
        let parsed = parse_one(&mut worker, &hit.path, &changed, symbol).and_then(|caller| {
            Ok((
                caller,
                parse_one(&mut worker, &helper_path, &v.helper, &helper)?,
            ))
        });
        let (caller, extracted) = match parsed {
            Ok(pair) => pair,
            Err(e) => {
                proposals
                    .push(json!({"strategy":v.strategy,"status":"invalid","reason":e.to_string()}));
                continue;
            }
        };
        let (costs, quality) = arch::delta(m, &caller, Some(&extracted));
        let comparison = design::compare::compare(
            m,
            &caller,
            Some(&extracted),
            stable_read,
            &mut z3::Z3::default(),
        );
        let safety = design::compare::assess(&comparison, Some(&original));
        entries.push((
            v.strategy.to_string(),
            costs,
            safety["decision"].as_str().unwrap().to_string(),
        ));
        let patch = (comparison["status"] == "equivalent_in_model").then(|| edit.patch(&v));
        proposals.push(json!({"strategy":v.strategy,"status":comparison["status"],
            "replacement":v.replacement,"helper_source":v.helper,"patch":patch,
            "architecture":quality,"comparison":comparison,"safety":safety}));
    }
    let baseline = arch::measure(m);
    let ranking = arch::rank(arch::Costs::new(&baseline, None), &entries);
    Ok(envelope(
        &view.snapshot,
        json!({"symbol":symbol,"key":hit.key(),"status":"evaluated",
        "path":hit.path,"sha256":hit.sha256,"region":region,"responsibility_boundary":boundary,"helper":helper,"helper_path":helper_path,
        "naming":if target.is_some(){"explicit"}else{"allocation_template"},
        "baseline":baseline,"proposals":proposals,"ranking":ranking}),
    ))
}
