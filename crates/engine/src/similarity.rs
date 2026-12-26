//! Stream the current snapshot once. Retain at most K neighbors per source group.
use super::effect_catalog;
use anyhow::{Result, ensure};
use ir_analysis::design::{
    self,
    responsibilities::abstractions::similarity::{self, Profile, Score},
};
use ir_core::{Located, Op};
use ir_store::View;
use serde_json::{Value, json};
use std::collections::BTreeMap;

struct Neighbor {
    score: Score,
    symbol: String,
    key: String,
    id: usize,
    explanation: Value,
}

struct Search {
    source: Profile,
    compared: usize,
    definitions: usize,
    identical: usize,
    equal_facts: BTreeMap<&'static str, usize>,
    top: Vec<Neighbor>,
}

impl Search {
    fn consider(&mut self, hit: &Located, groups: &[Profile], limit: usize) {
        let mut best = None;
        for group in groups {
            let Some(score) = self.source.score(group) else {
                continue;
            };
            self.compared += 1;
            for (&key, count) in &mut self.equal_facts {
                *count += usize::from(self.source.reference()[key] == group.reference()[key]);
            }
            if best.is_none_or(|(s, _)| score > s) {
                best = Some((score, group));
            }
        }
        let Some((score, other)) = best else { return };
        self.definitions += 1;
        self.identical += usize::from(score.same_profile);
        if self.top.len() == limit && self.top[limit - 1].score > score {
            return;
        }
        let mut explanation = self.source.explain(other, score);
        let key = hit.key();
        explanation["definition"] = json!({"symbol":hit.method.symbol,"path":hit.path,"line":hit.method.span.line,"key":key});
        self.top.push(Neighbor {
            score,
            symbol: hit.method.symbol.0.clone(),
            key,
            id: other.id(),
            explanation,
        });
        self.top.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| (&a.symbol, &a.key, a.id).cmp(&(&b.symbol, &b.key, b.id)))
        });
        self.top.truncate(limit);
    }
    fn result(self) -> Value {
        json!({"source":self.source.reference(),"compared_groups":self.compared,"compared_definitions":self.definitions,
            "same_profile_definitions":self.identical,"groups_with_equal_evidence":self.equal_facts,"neighbors":self.top.into_iter().map(|v|v.explanation).collect::<Vec<_>>()})
    }
}

pub(super) fn search(
    view: &View<'_>,
    symbol: &str,
    candidate: Option<usize>,
    limit: u8,
) -> Result<Value> {
    ensure!((1..=20).contains(&limit), "expected_limit_1_to_20");
    let hits = view.find(symbol)?;
    let [source] = hits.as_slice() else {
        return Ok(
            json!({"symbol":symbol,"status":if hits.is_empty(){"missing"}else{"ambiguous"},
            "keys":hits.iter().map(Located::key).collect::<Vec<_>>(),"results":[]}),
        );
    };
    let m = &source.method;
    let skip = |reason: Value| json!({"status":"skipped","symbol":symbol,"key":source.key(),"limitation":reason,"results":[]});
    let profiles = match similarity::profiles(m, &effect_catalog(view, m)?) {
        Ok(items) => items,
        Err(limitation) => return Ok(skip(limitation)),
    };
    if profiles.is_empty() {
        return Ok(skip(json!({"reason":"no_abstractions"})));
    }
    let mut searches: Vec<_> = profiles
        .into_iter()
        .filter(|p| candidate.is_none_or(|id| p.id() == id))
        .map(|source| Search {
            equal_facts: source.evidence_counts(),
            source,
            compared: 0,
            definitions: 0,
            identical: 0,
            top: vec![],
        })
        .collect();
    if searches.is_empty() {
        return Ok(skip(
            json!({"reason":"unknown_candidate","candidate":candidate}),
        ));
    }
    let mut scanned = 0;
    let mut no_write = 0;
    let mut empty = 0;
    let mut indexed = 0;
    let mut candidates = 0;
    let mut skipped = BTreeMap::<String, usize>::new();
    view.visit_others(symbol, |hit| {
        scanned += 1;
        let method = &hit.method;
        // Both a shared local result and a captured update require a write.
        if !method
            .arena
            .exprs
            .iter()
            .any(|e| matches!(e.op, Op::Write { .. }))
        {
            no_write += 1;
            return Ok(());
        }
        // Only state contracts can contribute stability-dependent laws to a
        // profile. Avoid selector lookups for ordinary non-capturing methods.
        let captured = method
            .arena
            .exprs
            .iter()
            .any(|e| matches!(e.op, Op::Write { depth: 1.., .. }));
        let catalog = if !captured || design::repeated_selectors(method).is_empty() {
            design::Catalog::default()
        } else {
            effect_catalog(view, method)?
        };
        match similarity::profiles(method, &catalog) {
            Err(limitation) => {
                *skipped
                    .entry(
                        limitation["reason"]
                            .as_str()
                            .unwrap_or("unknown")
                            .to_owned(),
                    )
                    .or_default() += 1
            }
            Ok(groups) if groups.is_empty() => empty += 1,
            Ok(groups) => {
                indexed += 1;
                candidates += groups.len();
                for search in &mut searches {
                    search.consider(&hit, &groups, usize::from(limit));
                }
            }
        }
        Ok(())
    })?;
    Ok(
        json!({"symbol":symbol,"key":source.key(),"status":"searched","limit":limit,
        "coverage":{"other_definitions":scanned,"no_write":no_write,"no_groups":empty,"with_groups":indexed,
            "groups":candidates,"limitations":skipped},
        "results":searches.into_iter().map(Search::result).collect::<Vec<_>>()}),
    )
}
