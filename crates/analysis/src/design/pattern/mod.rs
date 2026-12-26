//! Scoped first-order anti-unification of ordered Expression IR trees.
mod evidence;
mod terms;

use ir_core::Method;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use terms::{Arena, Id, Result, Tree};

#[derive(Serialize)]
struct Variable {
    id: usize,
    left: Id,
    right: Id,
    occurrences: Vec<Value>,
}

struct Builder<'a> {
    left: &'a Method,
    right: &'a Method,
    arena: Arena,
    common: Vec<Value>,
    variables: Vec<Variable>,
    pairs: BTreeMap<(usize, usize, Id, Id), usize>,
}

impl Builder<'_> {
    fn join(&mut self, l: &Tree, r: &Tree, path: &mut Vec<usize>, parent: &str) -> Id {
        let left = &self.arena.terms[l.term];
        let right = &self.arena.terms[r.term];
        if left.head != right.head || l.children.len() != r.children.len() {
            // A mismatch in a block send abstracts the whole invocation.
            // In particular, its yield arity and its body cannot vary separately.
            let kind = if left.head["block"] == true && right.head["block"] == true {
                "block_call"
            } else if parent == "write" {
                "assigned_value"
            } else if left.head["kind"] == "scope" {
                "scope"
            } else if left.head["kind"] == "sequence" {
                "sequence"
            } else if left.head["kind"] == "literal" && right.head["kind"] == "literal" {
                "literal"
            } else {
                "expression"
            };
            let occurrence = json!({"path":path,"kind":kind,
                "left":evidence::describe(self.left,&self.arena,l),"right":evidence::describe(self.right,&self.arena,r)});
            let key = (l.scope.0, r.scope.0, l.term, r.term);
            let id = *self.pairs.entry(key).or_insert_with(|| {
                let id = self.variables.len();
                self.variables.push(Variable {
                    id,
                    left: l.term,
                    right: r.term,
                    occurrences: vec![],
                });
                id
            });
            self.variables[id].occurrences.push(occurrence);
            return self.arena.intern(json!({"kind":"hole","id":id}), vec![]);
        }
        let head = left.head.clone();
        let kind = head["kind"].as_str().expect("term kind");
        let mut children = vec![];
        for (i, (a, b)) in l.children.iter().zip(&r.children).enumerate() {
            path.push(i);
            children.push(self.join(a, b, path, kind));
            path.pop();
        }
        let term = self.arena.intern(head, children);
        if l.expr.is_some() {
            self.common.push(
                json!({"term":term,"path":path,"left":l.at(self.left),"right":r.at(self.right)}),
            );
        }
        term
    }

    // Replay substitutions against the public term table, preserving sharing.
    fn instantiate(&mut self, root: Id, left: bool) -> Id {
        let mut terms = vec![];
        for id in 0..=root {
            let term = &self.arena.terms[id];
            if term.head["kind"] == "hole" {
                let v = &self.variables[term.head["id"].as_u64().expect("hole id") as usize];
                terms.push(if left { v.left } else { v.right });
            } else {
                let children = term.children.iter().map(|&c| terms[c]).collect();
                terms.push(self.arena.intern(term.head.clone(), children));
            }
        }
        terms[root]
    }

    fn result_flow(&self, side: &str, m: &Method) -> Option<Value> {
        let (binding, initial, last) = evidence::result_slot(m)?;
        let mut init = None;
        let mut uses = vec![];
        for variable in &self.variables {
            for occurrence in &variable.occurrences {
                let facts = &occurrence[side];
                if facts["at"]["expr"] == initial {
                    init = Some(variable.id);
                }
                for call in facts["calls"].as_array()? {
                    if call["receiver_binding"] == binding.0 {
                        uses.push(json!({"hole":variable.id,"call":call}));
                    }
                }
            }
        }
        Some(
            json!({"binding":binding,"initializer":initial,"initializer_hole":init,"receiver_uses":uses,"return_read":last}),
        )
    }
}

pub fn generalize(left: &Method, right: &Method) -> Result<Value> {
    let mut arena = Arena::default();
    let l = terms::lower(left, &mut arena)?;
    let r = terms::lower(right, &mut arena)?;
    if arena.terms[l.term].head != arena.terms[r.term].head {
        return Err("incompatible_method_slots");
    }
    let mut b = Builder {
        left,
        right,
        arena,
        common: vec![],
        variables: vec![],
        pairs: BTreeMap::new(),
    };
    let root = b.join(&l, &r, &mut vec![], "root");
    let left_replay = b.instantiate(root, true);
    let right_replay = b.instantiate(root, false);
    if (left_replay, right_replay) != (l.term, r.term) {
        return Err("substitution_mismatch");
    }
    let body = *b.arena.terms[root].children.last().expect("method body");
    if b.arena.terms[body].head["kind"] == "hole" {
        return Err("incompatible_body_length");
    }
    let left_flow = b.result_flow("left", left);
    let right_flow = b.result_flow("right", right);
    let mut links = vec![];
    if let (Some(a), Some(z)) = (&left_flow, &right_flow)
        && a["initializer_hole"].is_number()
        && a["initializer_hole"] == z["initializer_hole"]
    {
        for var in &b.variables {
            let uses = |flow: &Value| {
                flow["receiver_uses"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|u| u["hole"] == var.id))
            };
            if uses(a) && uses(z) {
                links.push(json!({"kind":"result_receiver","initializer":a["initializer_hole"],"consumer":var.id,
                    "left_binding":a["binding"],"right_binding":z["binding"]}));
            }
        }
    }
    let common = b.common.len();
    let body_index = l.children.len() - 1;
    let common_body = b
        .common
        .iter()
        .filter(|e| e["path"][0] == body_index)
        .count();
    let mut review = vec!["verify_dispatch_and_behavior"];
    if common_body == 0 {
        review.push("no_common_body_expression");
    }
    if !links.is_empty() {
        review.push("keep_observed_substitutions_together");
    }
    if b.variables.iter().any(|v| v.occurrences.len() > 1) {
        review.push("preserve_repeated_evaluations");
    }
    let outline = terms::outline(left, &b.arena, root, &l);
    let holes: usize = b.variables.iter().map(|v| v.occurrences.len()).sum();
    Ok(
        json!({"version":1,"root":root,"outline":outline,"review":review,"terms":b.arena.terms,"variables":b.variables,
        "common":b.common,"left":evidence::source(left),"right":evidence::source(right),
        "result_flow":{"left":left_flow,"right":right_flow},"links":links,
        "metrics":{"common_expressions":common,"common_body_expressions":common_body,"left_expressions":left.arena.exprs.len(),"right_expressions":right.arena.exprs.len(),
            "variables":b.variables.len(),"occurrences":holes},
        "replay":{"left":{"source":l.term,"instantiated":left_replay},"right":{"source":r.term,"instantiated":right_replay}},
        "behavior":"unverified"}),
    )
}
