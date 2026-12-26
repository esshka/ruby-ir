//! Non-destructive rewrite overlay. Only unconditional aliases enter canonical[].
use super::{
    effects::Group,
    ir::{Report, Term, ValueId as V},
};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Serialize)]
pub struct Rewrite {
    pub source: V,
    pub rule: &'static str,
    pub operands: Vec<V>,
    pub status: &'static str,
    pub requires: Vec<&'static str>,
    pub stability_groups: Vec<usize>,
    pub comparison: Option<V>,
}
#[derive(Serialize)]
pub struct Simplified {
    pub rewrites: Vec<Rewrite>,
    #[serde(skip)]
    pub canonical: Vec<V>,
    #[serde(skip)]
    pub group: Vec<Option<usize>>,
}

impl Simplified {
    pub fn root(&self, v: V) -> V {
        self.canonical[v.0]
    }
    pub fn same(&self, a: V, b: V, conditions: &mut BTreeSet<usize>) -> bool {
        let (a, b) = (self.root(a), self.root(b));
        if a == b {
            return true;
        }
        if let Some(g) = self.group[a.0]
            && self.group[b.0] == Some(g)
        {
            conditions.insert(g);
            return true;
        }
        false
    }
    fn alias(&mut self, source: V, target: V, rule: &'static str) {
        let v = self.root(target);
        self.canonical[source.0] = v;
        self.rewrites.push(Rewrite {
            source,
            rule,
            operands: vec![v],
            status: "structural",
            requires: vec![],
            stability_groups: vec![],
            comparison: None,
        });
    }
    fn numeric(
        &mut self,
        source: V,
        rule: &'static str,
        operands: Vec<V>,
        groups: BTreeSet<usize>,
        comparison: Option<V>,
    ) {
        self.rewrites.push(Rewrite {
            source,
            rule,
            operands,
            status: "conditional",
            requires: vec!["exact_ordered_numbers", "standard_numeric_dispatch"],
            stability_groups: groups.into_iter().collect(),
            comparison,
        });
    }
    // A pair of alternatives must have precisely the same context and
    // opposite outcomes of the same test. Similar-looking guards do not suffice.
    fn split(&self, r: &Report<'_>, a: V, b: V) -> Option<(V, V, bool)> {
        let parts = |v: V| {
            let (base, test) = match r.values[self.root(v).0].term {
                Term::All { left, right } => (self.root(left), right),
                _ => (V(0), self.root(v)),
            };
            match r.values[test.0].term {
                Term::Test { value, truthy } => Some((base, value, truthy)),
                _ => None,
            }
        };
        let (p, x, t) = parts(a)?;
        let (q, y, f) = parts(b)?;
        (p == q && x == y && t != f).then_some((p, x, t))
    }
    fn extremum(&mut self, r: &Report<'_>, id: V) {
        let Term::Phi { arms } = &r.values[id.0].term else {
            return;
        };
        let [a, b] = arms.as_slice() else { return };
        let Some((_, test, truthy)) = self.split(r, a.guard, b.guard) else {
            return;
        };
        let Term::Call {
            name,
            receiver: Some(l),
            args,
            safe: false,
            block: None,
            setter: false,
        } = &r.values[self.root(test).0].term
        else {
            return;
        };
        let [right] = args.as_slice() else { return };
        let (large, small) = match *name {
            ">=" | ">" => (*l, *right),
            "<=" | "<" => (*right, *l),
            _ => return,
        };
        let (yes, no) = if truthy {
            (a.value, b.value)
        } else {
            (b.value, a.value)
        };
        for (rule, t, f) in [("min", small, large), ("max", large, small)] {
            let mut groups = BTreeSet::new();
            if self.same(yes, t, &mut groups) && self.same(no, f, &mut groups) {
                self.numeric(
                    id,
                    rule,
                    vec![self.root(*l), self.root(*right)],
                    groups,
                    Some(test),
                );
                break;
            }
        }
    }
}

pub fn binary<'a>(r: &'a Report<'_>, v: V) -> Option<(&'a str, V, V)> {
    match &r.values[v.0].term {
        Term::Operator { name, left, right } => Some((name, *left, *right)),
        Term::Call {
            name,
            receiver: Some(left),
            args,
            safe: false,
            block: None,
            setter: false,
        } if args.len() == 1 => Some((name, *left, args[0])),
        _ => None,
    }
}
pub fn integer(r: &Report<'_>, v: V) -> Option<i64> {
    if let Term::Literal {
        form: "integer_node",
        text,
    } = r.values[v.0].term
    {
        let n = text.parse::<i64>().ok()?;
        if n.to_string() == text {
            return Some(n);
        }
    }
    None
}

pub fn simplify(r: &Report<'_>, groups: &[Group<'_>]) -> Simplified {
    let mut s = Simplified {
        rewrites: vec![],
        canonical: (0..r.values.len()).map(V).collect(),
        group: vec![None; r.values.len()],
    };
    for (i, g) in groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.status == "conditional")
    {
        for v in &g.values {
            s.group[v.0] = Some(i);
        }
    }
    for (i, v) in r.values.iter().enumerate() {
        let id = V(i);
        match &v.term {
            Term::Assignment { input, .. } => s.alias(id, *input, "assignment_value"),
            Term::Any { guards } => {
                if let [a, b] = guards.as_slice()
                    && let Some((base, _, _)) = s.split(r, *a, *b)
                {
                    s.alias(id, base, "complementary_paths")
                }
            }
            Term::Phi { arms } => {
                if let Some(first) = arms.first()
                    && arms.iter().all(|a| s.root(a.value) == s.root(first.value))
                {
                    s.alias(id, first.value, "identical_inputs");
                } else {
                    s.extremum(r, id);
                }
            }
            _ => {
                if let Some((op, a, b)) = binary(r, id) {
                    let (a, b) = (s.root(a), s.root(b));
                    match (op, integer(r, b)) {
                        ("+" | "-", Some(0)) | ("*", Some(1)) => {
                            s.numeric(id, "identity", vec![a], BTreeSet::new(), None)
                        }
                        ("-", _) if a == b => s.numeric(id, "zero", vec![], BTreeSet::new(), None),
                        _ => {}
                    }
                }
            }
        }
    }
    s
}
