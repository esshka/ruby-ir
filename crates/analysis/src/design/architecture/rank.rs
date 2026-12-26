use super::Costs;
use serde::Serialize;

#[derive(Serialize)]
pub struct Ranking {
    pub strict_front: Vec<String>,
    pub conditional_front: Vec<String>,
    pub extraction_choices: Vec<String>,
    pub decision: &'static str,
}
fn dominates(a: &Costs, b: &Costs) -> bool {
    a != b && a.vector().into_iter().zip(b.vector()).all(|(x, y)| x <= y)
}
fn front(entries: &[(String, Costs)]) -> Vec<String> {
    entries
        .iter()
        .filter(|(_, x)| !entries.iter().any(|(_, y)| dominates(y, x)))
        .map(|(k, _)| k.clone())
        .collect()
}

/// Behavioral requirements come first. No cost can compensate for a failed
/// equivalence check. "keep" remains a legitimate alternative.
pub fn rank(base: Costs, entries: &[(String, Costs, String)]) -> Ranking {
    let mut strict = vec![("keep".to_string(), base)];
    let mut conditional = vec![];
    for (k, c, status) in entries {
        match status.as_str() {
            "preserved_in_model" => strict.push((k.clone(), *c)),
            "requires_read_contract" => conditional.push((k.clone(), *c)),
            _ => {}
        }
    }
    let strict_front = front(&strict);
    let extraction_choices: Vec<_> = strict
        .iter()
        .filter(|(name, c)| {
            strict_front.contains(name)
                && c.max_method_decisions < base.max_method_decisions
                && c.total_decisions <= base.total_decisions
        })
        .map(|(name, _)| name.clone())
        .collect();
    let decision = match extraction_choices.len() {
        0 => "keep",
        1 => "review_extraction",
        _ => "review_tradeoffs",
    };
    Ranking {
        strict_front,
        conditional_front: front(&conditional),
        extraction_choices,
        decision,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quality_never_promotes_a_failed_or_conditional_change() {
        let base = Costs {
            max_method_decisions: 4,
            total_decisions: 4,
            methods: 1,
            class_edges: 0,
            input_read_sites: 3,
            helper_parameters: 0,
            helper_input_read_sites: 0,
        };
        let pass = Costs {
            methods: 2,
            max_method_decisions: 3,
            ..base
        };
        let worse = Costs {
            class_edges: 3,
            ..pass
        };
        let better = Costs {
            max_method_decisions: 1,
            total_decisions: 1,
            ..pass
        };
        let r = rank(
            base,
            &[
                ("first".into(), pass, "preserved_in_model".into()),
                ("dominated".into(), worse, "preserved_in_model".into()),
                ("blocked".into(), better, "behavior_changed".into()),
                ("unknown".into(), better, "unverified".into()),
                ("hypothesis".into(), better, "requires_read_contract".into()),
            ],
        );
        assert_eq!(r.strict_front, ["keep", "first"]);
        assert_eq!(r.extraction_choices, ["first"]);
        assert_eq!(r.conditional_front, ["hypothesis"]);
    }
}
