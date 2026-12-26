//! Resolve both sides within the same SQLite view. Similarity selects a
//! possible pair, but anti-unification always compares the entire methods.
use super::{effect_catalog, similarity};
use anyhow::Result;
use ir_analysis::design::{pattern, responsibilities::abstractions::similarity as profiles};
use ir_core::Located;
use ir_store::View;
use serde_json::{Value, json};

fn identity(hit: &Located) -> Value {
    json!({"key":hit.key(),"symbol":hit.method.symbol,"path":hit.path,"line":hit.method.span.line})
}

fn anchors(view: &View<'_>, left: &Located, right: &Located) -> Result<Value> {
    let extract = |hit: &Located| -> Result<_> {
        let m = &hit.method;
        Ok(profiles::pattern_context(m, &effect_catalog(view, m)?))
    };
    let (lhs, lc) = extract(left)?;
    let (rhs, rc) = extract(right)?;
    let (a, b) = match (lhs, rhs) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(reason), _) | (_, Err(reason)) => {
            return Ok(json!({"status":"unavailable","limitation":reason,"left":lc,"right":rc}));
        }
    };
    let mut matches = vec![];
    for x in &a {
        for y in &b {
            if let Some(score) = x.score(y)
                && score.same_profile
            {
                matches.push(
                    json!({"kind":x.reference()["kind"],"left":x.id(),"right":y.id(),
                    "left_units":x.reference()["members"],"right_units":y.reference()["members"]}),
                );
            }
        }
    }
    Ok(json!({"status":"compared","same_profiles":matches,"left":lc,"right":rc}))
}

pub(super) fn query(
    view: &View<'_>,
    left: &str,
    right: Option<&str>,
    candidate: Option<usize>,
) -> Result<Value> {
    let skip =
        |reason: &str, detail: Value| json!({"status":"skipped","reason":reason,"detail":detail});
    let (target, selection) = match (right, candidate) {
        (Some(symbol), None) => (symbol.to_owned(), json!({"mode":"explicit"})),
        (None, Some(id)) => {
            let search = similarity::search(view, left, Some(id), 1)?;
            if search["status"] != "searched" {
                return Ok(skip("source_search_unavailable", search));
            }
            let result = &search["results"][0];
            let count = &result["same_profile_definitions"];
            if count != 1 {
                return Ok(skip(
                    "expected_one_same_profile_definition",
                    json!({"candidate":id,"count":count}),
                ));
            }
            let best = &result["neighbors"][0];
            let Some(symbol) = best["definition"]["symbol"].as_str() else {
                return Ok(skip("missing_neighbor", Value::Null));
            };
            (
                symbol.to_owned(),
                json!({"mode":"same_profile","left_candidate":id,"right_candidate":best["target"]["candidate"]}),
            )
        }
        _ => return Ok(skip("expected_symbol_or_candidate", Value::Null)),
    };
    if left == target {
        return Ok(skip("same_symbol", json!(left)));
    }
    let lhs = view.find(left)?;
    let rhs = view.find(&target)?;
    let ([l], [r]) = (lhs.as_slice(), rhs.as_slice()) else {
        return Ok(skip(
            "expected_unique_definitions",
            json!({"left":left,"left_count":lhs.len(),"right":target,"right_count":rhs.len()}),
        ));
    };
    match pattern::generalize(&l.method, &r.method) {
        Ok(ir) => Ok(
            json!({"status":"generalized","selection":selection,"left":identity(l),"right":identity(r),
            "anchors":anchors(view,l,r)?,"pattern":ir}),
        ),
        Err(reason) => Ok(skip(
            reason,
            json!({"left":identity(l),"right":identity(r)}),
        )),
    }
}
