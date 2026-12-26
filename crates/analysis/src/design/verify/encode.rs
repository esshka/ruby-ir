//! Translate the dependency slice of the original Value IR into typed QF_LIA.
//! All SMT identifiers are generated. Ruby source and selector strings are never interpolated.
use super::super::{
    ir::{Report, Term, ValueId as V},
    simplify,
};
use super::{Error, Result};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
pub enum Sort {
    Int,
    Bool,
}
use Sort::*;

pub struct Encoder<'a> {
    report: &'a Report<'a>,
    pub script: String,
    sorts: BTreeMap<usize, Sort>,
    inputs: Vec<V>,
}
impl<'a> Encoder<'a> {
    pub fn new(report: &'a Report<'a>) -> Self {
        Self{report,script:"(set-logic QF_LIA)\n(declare-const accumulated Int)\n(declare-const original Int)\n".into(),sorts:BTreeMap::new(),inputs:vec![]}
    }
    pub fn int(&mut self, v: V) -> Result<String> {
        self.encode(v, Int, 0)
    }
    pub fn boolean(&mut self, v: V) -> Result<String> {
        self.encode(v, Bool, 0)
    }
    /// The amount that a subtractive update removes from the carried value.
    pub fn decrement(&mut self, mut out: V) -> Result<V> {
        while let Term::Assignment { input, .. } = self.report.values[out.0].term {
            out = input;
        }
        let Some(("-", _, right)) = simplify::binary(self.report, out) else {
            return Err(Error::at("preview_mismatch", out));
        };
        self.int(right)?;
        Ok(right)
    }
    /// Free values, each with the path on which it is observed. Encoding a
    /// guard can add further free values.
    pub fn guarded_inputs(&mut self, guards: &BTreeMap<usize, V>) -> Result<Vec<(V, Option<V>)>> {
        let mut result: Vec<(V, Option<V>)> = vec![];
        while let Some(&v) = self.inputs.get(result.len()) {
            let guard = guards.get(&v.0).copied();
            if let Some(g) = guard {
                self.boolean(g)?;
            }
            result.push((v, guard));
        }
        Ok(result)
    }
    pub fn is_integer(&self, v: V) -> bool {
        self.sorts.get(&v.0) == Some(&Int)
    }
    fn encode(&mut self, v: V, sort: Sort, depth: usize) -> Result<String> {
        let id = format!("v{}", v.0);
        if let Some(s) = self.sorts.get(&v.0) {
            return if *s == sort {
                Ok(id)
            } else {
                Err(Error::at("mixed_sorts", v))
            };
        }
        if depth > 256 || self.sorts.len() >= 4096 {
            return Err(Error::at("encoding_budget", v));
        }
        let d = depth + 1;
        let r = self.report;
        let unsupported = || Error::at("unsupported_term", v);
        let term = &r.values[v.0].term;
        let body = match term {
            Term::Always if sort == Bool => Some("true".into()),
            Term::Nil if sort == Bool => Some("false".into()),
            Term::Literal { form, .. } if sort == Bool => Some(
                match *form {
                    "false_node" | "nil_node" => "false",
                    "true_node" | "integer_node" => "true",
                    _ => return Err(unsupported()),
                }
                .into(),
            ),
            Term::Literal { .. } if sort == Int => {
                let n = simplify::integer(r, v).ok_or_else(unsupported)?;
                Some(if n < 0 {
                    format!("(- {})", n.unsigned_abs())
                } else {
                    n.to_string()
                })
            }
            Term::Current { .. } if sort == Int => None,
            Term::Parameter { .. } | Term::Item { .. } | Term::Field { .. } => None,
            Term::Assignment { input, .. } => Some(self.encode(*input, sort, d)?),
            Term::Call {
                name,
                args,
                block: None,
                safe: false,
                setter: false,
                ..
            } if args.is_empty() && !matches!(*name, "!" | "-@" | "+@" | "~") => None,
            Term::Call { .. } | Term::Operator { .. } => {
                let (op, left, right) = simplify::binary(r, v).ok_or_else(unsupported)?;
                let op = match (op, sort) {
                    ("+", Int) => "+",
                    ("-", Int) => "-",
                    ("<", Bool) => "<",
                    ("<=", Bool) => "<=",
                    (">", Bool) => ">",
                    (">=", Bool) => ">=",
                    ("==", Bool) => "=",
                    ("!=", Bool) => "distinct",
                    _ => return Err(unsupported()),
                };
                let l = self.encode(left, Int, d)?;
                let h = self.encode(right, Int, d)?;
                Some(format!("({op} {l} {h})"))
            }
            Term::Test { value, truthy } if sort == Bool => {
                let test = self.encode(*value, Bool, d)?;
                Some(if *truthy {
                    test
                } else {
                    format!("(not {test})")
                })
            }
            Term::All { left, right } if sort == Bool => {
                let a = self.encode(*left, Bool, d)?;
                let b = self.encode(*right, Bool, d)?;
                Some(format!("(and {a} {b})"))
            }
            Term::Any { guards } if sort == Bool => {
                let guards = guards
                    .iter()
                    .map(|&v| self.encode(v, Bool, d))
                    .collect::<Result<Vec<_>>>()?;
                Some(format!("(or {})", guards.join(" ")))
            }
            // A transition obligation is conditional on this activation existing.
            Term::HasItem {
                stage: "first" | "preview",
                expected,
                ..
            } if sort == Bool => Some(expected.to_string()),
            Term::Phi { arms } if !arms.is_empty() && arms.len() <= 64 => {
                // The final arm is the default only within the enclosing path.
                // Never assert a branch guard globally: skipped values must not constrain other paths.
                let mut acc = None;
                for arm in arms.iter().rev() {
                    let value = self.encode(arm.value, sort, d)?;
                    let guard = self.encode(arm.guard, Bool, d)?;
                    acc = Some(match acc {
                        None => value,
                        Some(other) => format!("(ite {guard} {value} {other})"),
                    });
                }
                acc
            }
            _ => return Err(unsupported()),
        };
        let ty = if sort == Int { "Int" } else { "Bool" };
        self.script
            .push_str(&format!("(declare-const {id} {ty})\n"));
        if let Some(expr) = body {
            self.script.push_str(&format!("(assert (= {id} {expr}))\n"));
        } else {
            self.inputs.push(v);
        }
        self.sorts.insert(v.0, sort);
        Ok(id)
    }
    pub fn names(&self) -> Vec<String> {
        self.sorts.keys().map(|i| format!("v{i}")).collect()
    }
}
