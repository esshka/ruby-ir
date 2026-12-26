//! Evidence overlays on an immutable provenance report.
pub mod architecture;
pub mod compare;
mod effects;
mod invariants;
pub mod pattern;
pub mod realization;
pub mod responsibilities;
mod simplify;
use crate::block_flow::provenance::ir;
pub use effects::{Candidate, Catalog, repeated_selectors, summarize};
use ir_core::Method;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq)]
pub enum Pass {
    Effects,
    Simplify,
    Invariants,
}

pub fn inspect(m: &Method, pass: Pass, catalog: Catalog) -> Value {
    let summary = summarize(m);
    let mut result = json!({"method":summary,"lookup":catalog});
    match crate::provenance(m, 0) {
        crate::Provenance::Unknown { limitation } => {
            result["status"] = json!("unknown");
            result["limitation"] = json!(limitation);
        }
        crate::Provenance::Modeled(r) => {
            result["status"] = json!("modeled");
            result["model"] = json!(r.model);
            let groups = effects::groups(m, &r, &catalog);
            result["stability_groups"] = json!(groups);
            if pass != Pass::Effects {
                let s = simplify::simplify(&r, &groups);
                result["rewrites"] = json!(s.rewrites);
                if pass == Pass::Invariants {
                    result["discoveries"] = json!(invariants::discover(&r, &s));
                }
            }
        }
    }
    result
}

pub mod verify;
