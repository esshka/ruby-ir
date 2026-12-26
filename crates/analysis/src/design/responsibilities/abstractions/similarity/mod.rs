//! Cross-definition retrieval, never a behavioral equivalence verdict.
mod profile;
use super::{Catalog, analyze, groups::Graph};
use ir_core::Method;
use profile::Bag;
pub use profile::Profile;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub fn profiles(m: &Method, catalog: &Catalog) -> Result<Vec<Profile>, Value> {
    profiles_for(m, &analyze(m, catalog))
}

/// Whole-method pattern comparison also needs the mandatory guard outcomes
/// of the owning unit for each variation. Build them from the same discovery.
pub fn pattern_context(m: &Method, catalog: &Catalog) -> (Result<Vec<Profile>, Value>, Value) {
    let d = analyze(m, catalog);
    let profiles = profiles_for(m, &d);
    if d.metadata["status"] != "modeled" {
        return (
            profiles,
            json!({"status":"unavailable","limitation":d.metadata["limitation"]}),
        );
    }
    let mut incoming = vec![vec![]; d.units.len()];
    for edge in &d.edges {
        if matches!(edge["kind"].as_str(), Some("control" | "activation")) {
            incoming[edge["to"].as_u64().expect("unit") as usize].push(edge);
        }
    }
    let units: Vec<_> = d
        .units
        .iter()
        .map(|u| {
            json!({"id":u.id,"kind":u.kind,"expressions":u.expressions,
        "roots":u.roots,"reachability":u.reachability,"requires":incoming[u.id]})
        })
        .collect();
    (profiles, json!({"status":"modeled","units":units}))
}

fn profiles_for(m: &Method, d: &super::Discovery) -> Result<Vec<Profile>, Value> {
    if d.metadata["status"] != "modeled" {
        return Err(d.metadata["limitation"].clone());
    }
    let graph = Graph::new(m, d);
    let groups = graph
        .candidates()
        .map_err(|reason| json!({"reason":reason}))?;
    let kinds: Vec<_> = d.units.iter().map(|u| profile::label(u.kind)).collect();
    Ok(groups
        .iter()
        .enumerate()
        .map(|(id, g)| Profile::build(m, d, &graph, g, id, &kinds))
        .collect())
}

// Equal weight for each nonempty feature family. Integer arithmetic keeps
// ranking reproducible and avoids giving a reward for two absent features.
const CHANNELS: [&str; 6] = [
    "structure",
    "expressions",
    "flow",
    "context",
    "contracts",
    "effects",
];

fn overlap(x: &Bag, y: &Bag) -> (usize, usize) {
    let common = x
        .iter()
        .map(|(token, n)| (*n).min(y.get(token).copied().unwrap_or(0)))
        .sum::<usize>();
    (
        common,
        x.values().sum::<usize>() + y.values().sum::<usize>() - common,
    )
}

fn difference(a: &Bag, b: &Bag) -> BTreeMap<String, usize> {
    a.iter()
        .filter_map(|(key, &n)| {
            let count = n.saturating_sub(b.get(key).copied().unwrap_or(0));
            (count > 0).then(|| (key.clone(), count))
        })
        .take(6)
        .collect()
}

#[derive(PartialEq, Eq, Ord, PartialOrd, Copy, Clone)]
pub struct Score {
    pub basis_points: usize,
    pub same_profile: bool,
}

impl Profile {
    pub fn id(&self) -> usize {
        self.id
    }
    pub fn reference(&self) -> &Value {
        &self.reference
    }
    // Count individual matching facts over all eligible groups, independently
    // of the top-K ranking. Empty source requirements carry no evidence.
    pub fn evidence_counts(&self) -> BTreeMap<&'static str, usize> {
        let mut counts = BTreeMap::new();
        if self.reference["shared_steps"]
            .as_u64()
            .is_some_and(|n| n > 0)
        {
            counts.insert("shared_steps", 0);
        }
        for key in ["state_updates", "conditional_laws"] {
            if self.reference[key]
                .as_array()
                .is_some_and(|v| !v.is_empty())
            {
                counts.insert(key, 0);
            }
        }
        counts
    }
    pub fn score(&self, other: &Self) -> Option<Score> {
        if self.form != other.form {
            return None;
        }
        let empty = Bag::new();
        let mut points = 0;
        let mut count = 0;
        for key in CHANNELS {
            let (common, union) = overlap(
                self.features.get(key).unwrap_or(&empty),
                other.features.get(key).unwrap_or(&empty),
            );
            if let Some(similarity) = (common * 10000).checked_div(union) {
                points += similarity;
                count += 1;
            }
        }
        let same_profile = self.features == other.features
            && self.wiring == other.wiring
            && self
                .units
                .iter()
                .map(|(_, k, ops)| (k, ops))
                .eq(other.units.iter().map(|(_, k, ops)| (k, ops)));
        Some(Score {
            basis_points: points / count,
            same_profile,
        })
    }

    // Pair equal normalized bodies first, then remaining units of the same
    // kind in lexical order. Pairing is explanatory and does not affect rank.
    fn alignment(&self, other: &Self) -> Value {
        let mut paired = BTreeMap::new();
        let mut used = BTreeSet::new();
        for exact in [true, false] {
            for (u, kind, ops) in &self.units {
                if paired.contains_key(u) {
                    continue;
                }
                if let Some((v, _, _)) = other
                    .units
                    .iter()
                    .find(|(v, k, o)| !used.contains(v) && k == kind && (!exact || o == ops))
                {
                    paired.insert(
                        *u,
                        json!({"source":u,"target":v,"kind":kind,"same_operations":exact}),
                    );
                    used.insert(*v);
                }
            }
        }
        let left: Vec<_> = self
            .units
            .iter()
            .map(|v| v.0)
            .filter(|u| !paired.contains_key(u))
            .collect();
        let right: Vec<_> = other
            .units
            .iter()
            .map(|v| v.0)
            .filter(|u| !used.contains(u))
            .collect();
        json!({"pairs":paired.into_values().collect::<Vec<_>>(),"source_only":left,"target_only":right})
    }

    pub fn explain(&self, other: &Self, score: Score) -> Value {
        let empty = Bag::new();
        let mut details = BTreeMap::new();
        let mut differences = BTreeSet::new();
        for key in CHANNELS {
            let a = self.features.get(key).unwrap_or(&empty);
            let b = other.features.get(key).unwrap_or(&empty);
            let (common, union) = overlap(a, b);
            if union == 0 {
                continue;
            }
            if common != union {
                differences.insert(key);
            }
            let shared: BTreeMap<_, _> = a
                .iter()
                .filter_map(|(key, n)| b.get(key).map(|m| (key, n.min(m))))
                .take(6)
                .collect();
            details.insert(
                key,
                json!({"common":common,"union":union,"basis_points":common*10000/union,
                "shared_sample":shared,"source_excess_sample":difference(a,b),"target_excess_sample":difference(b,a)}),
            );
        }
        let mut review = vec!["behavior_unverified"];
        if self.wiring != other.wiring {
            review.push("internal_wiring");
        }
        for key in [
            "selectors",
            "external_calls",
            "state_updates",
            "shared_steps",
            "conditional_laws",
            "state_usage",
        ] {
            if self.reference[key] != other.reference[key] {
                review.push(key);
            }
        }
        json!({"basis_points":score.basis_points,"relation":if score.same_profile{"same_profile"}else{"partial_overlap"},
            "target":other.reference,"components":details,"different_components":differences,
            "alignment":self.alignment(other),"review":review})
    }
}
