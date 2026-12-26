//! Branch-sensitive execution of one activation. Each state keeps the order
//! of reads, external sends and writes to the carried slot.
use super::{Circuit, Result};
use ir_core::{Exit, ExprId, Method, Op, Role};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) enum Val {
    Number(String),
    Condition(String),
    Item,
    Receiver,
    Object(String),
    Symbol(String),
    Group(String, Vec<Val>),
    Nil,
}
use Val::*;
impl Val {
    fn num(&self) -> Result<&str> {
        if let Number(s) = self {
            Ok(s)
        } else {
            Err("expected_integer".into())
        }
    }
    pub fn differences(&self, rhs: &Self, out: &mut Vec<String>) {
        match (self, rhs) {
            (Number(a), Number(b)) | (Condition(a), Condition(b)) => {
                if a != b {
                    out.push(format!("(distinct {a} {b})"))
                }
            }
            (Item, Item) | (Receiver, Receiver) | (Nil, Nil) => {}
            (Object(a), Object(b)) | (Symbol(a), Symbol(b)) if a == b => {}
            (Group(a, x), Group(b, y)) if a == b && x.len() == y.len() => {
                for (l, r) in x.iter().zip(y) {
                    l.differences(r, out)
                }
            }
            _ => out.push("true".into()),
        }
    }
    pub fn render(&self, model: &super::Model) -> Value {
        match self {
            Number(s) | Condition(s) => super::scalar(model, s),
            Item => json!({"item":true}),
            Receiver => json!({"self":true}),
            Object(name) => json!({"result_of":name}),
            Symbol(name) => json!({"symbol":name}),
            Group(form, items) => {
                json!({"form":form,"items":items.iter().map(|v|v.render(model)).collect::<Vec<_>>()})
            }
            Nil => Value::Null,
        }
    }
}

#[derive(Clone)]
pub(super) struct Event {
    pub kind: &'static str,
    pub selector: String,
    pub arguments: Vec<Val>,
    pub line: usize,
    pub owner: String,
}
impl Event {
    pub fn render(&self, model: &super::Model) -> Value {
        json!({"kind":self.kind,"selector":self.selector,"line":self.line,"owner":self.owner,
            "arguments":self.arguments.iter().map(|a|a.render(model)).collect::<Vec<_>>()})
    }
}

#[derive(Clone)]
pub(super) struct State {
    env: BTreeMap<usize, Val>,
    pub guards: Vec<String>,
    pub trace: Vec<Event>,
    pub outcome: &'static str,
    last: Val,
    pub inlined: bool,
}

impl State {
    pub fn after(&self, slot: usize) -> Result<&str> {
        self.env.get(&slot).ok_or("missing_carried_slot")?.num()
    }
    pub fn render(&self, slot: usize, m: &super::Model) -> Result<Value> {
        Ok(
            json!({"outcome":self.outcome,"after":super::scalar(m,self.after(slot)?),
            "trace":self.trace.iter().map(|e|e.render(m)).collect::<Vec<_>>() }),
        )
    }
    fn record(
        &mut self,
        m: &Method,
        id: ExprId,
        kind: &'static str,
        selector: &str,
        arguments: Vec<Val>,
    ) {
        self.trace.push(Event {
            kind,
            selector: selector.into(),
            arguments,
            owner: m.symbol.0.clone(),
            line: m.arena.exprs[id.0].span.line,
        });
    }
}

pub(super) fn paths(
    m: &Method,
    slot: usize,
    helper: Option<&Method>,
    c: &mut Circuit,
) -> Result<Vec<State>> {
    let block = &m.arena.scopes[1];
    let mut env = BTreeMap::from([(slot, Number("balance".into()))]);
    for b in &block.bindings {
        let v = match m.arena.bindings[b.0].role {
            Role::Parameter => Item,
            Role::Local => Nil,
            _ => return Err("unsupported_block_signature".into()),
        };
        env.insert(b.0, v);
    }
    let s = State {
        env,
        guards: vec![],
        trace: vec![],
        outcome: "normal",
        last: Nil,
        inlined: false,
    };
    let mut exec = Exec {
        m,
        helper,
        inside: false,
        c,
    };
    let paths = exec.sequence(&block.body, s, 0)?;
    if helper.is_some() && !paths.iter().any(|p| p.inlined) {
        return Err("helper_not_called".into());
    }
    Ok(paths)
}

struct Exec<'a, 'c> {
    m: &'a Method,
    helper: Option<&'a Method>,
    inside: bool,
    c: &'c mut Circuit,
}

impl Exec<'_, '_> {
    fn sequence(&mut self, body: &[ExprId], mut s: State, d: usize) -> Result<Vec<State>> {
        s.last = Nil;
        let mut states = vec![s];
        for &id in body {
            let mut next = vec![];
            for state in states {
                if state.outcome != "normal" {
                    next.push(state)
                } else {
                    next.extend(self.eval(id, state, d + 1)?);
                }
                if next.len() > 32 {
                    return Err("path_budget".into());
                }
            }
            states = next;
        }
        Ok(states)
    }
    fn simple(&mut self, id: ExprId, s: State, d: usize) -> Result<(State, Val)> {
        let mut out = self.eval(id, s, d + 1)?;
        if out.len() != 1 || out[0].outcome != "normal" {
            return Err("branch_in_operand".into());
        }
        let mut s = out.pop().unwrap();
        let value = std::mem::replace(&mut s.last, Nil);
        Ok((s, value))
    }
    fn args(&mut self, items: &[ExprId], mut s: State, d: usize) -> Result<(State, Vec<Val>)> {
        let mut args = vec![];
        for &i in items {
            let (next, v) = self.simple(i, s, d)?;
            s = next;
            args.push(v);
        }
        Ok((s, args))
    }
    fn inline(&mut self, h: &Method, mut s: State, args: Vec<Val>, d: usize) -> Result<Vec<State>> {
        let root = &h.arena.scopes[0];
        let params: Vec<_> = root
            .bindings
            .iter()
            .filter(|b| h.arena.bindings[b.0].role == Role::Parameter)
            .collect();
        let src = root
            .parameter_source
            .as_deref()
            .ok_or("reindex_for_parameter_metadata")?;
        if args.len() != params.len()
            || args.is_empty()
            || !src
                .split(',')
                .map(str::trim)
                .eq(params.iter().map(|b| h.arena.bindings[b.0].name.as_str()))
        {
            return Err("helper_requires_plain_positional_parameters".into());
        }
        let caller = std::mem::take(&mut s.env);
        for (b, v) in params.into_iter().zip(args) {
            s.env.insert(b.0, v);
        }
        s.inlined = true;
        let mut inner = Exec {
            m: h,
            inside: true,
            helper: None,
            c: self.c,
        };
        let mut paths = inner.sequence(&root.body, s, d + 1)?;
        for p in &mut paths {
            p.last.num()?;
            p.env = caller.clone();
        }
        Ok(paths)
    }
    fn eval(&mut self, id: ExprId, mut s: State, d: usize) -> Result<Vec<State>> {
        self.c.work += 1;
        if self.c.work > 8192 || d > 96 {
            return Err("execution_budget".into());
        }
        let m = self.m;
        let e = &m.arena.exprs[id.0];
        s.last = match &e.op {
            Op::Read { binding, .. } => s
                .env
                .get(&binding.0)
                .cloned()
                .ok_or("unsupported_external_local")?,
            Op::Literal { form, text } => match form.as_str() {
                "integer_node" => {
                    let n = text.parse::<i64>().map_err(|_| "unsupported_integer")?;
                    if n.to_string() != *text {
                        return Err("non_decimal_literal".into());
                    }
                    Number(self.c.define(
                        "Int",
                        if n < 0 {
                            format!("(- {})", n.unsigned_abs())
                        } else {
                            n.to_string()
                        },
                    ))
                }
                "symbol_node" => Symbol(text.clone()),
                "nil_node" => Nil,
                _ => return Err("unsupported_literal".into()),
            },
            Op::Write {
                binding,
                depth,
                operator,
                value,
            } => {
                let old = s.env.get(&binding.0).cloned();
                let mut out = self.eval(*value, s, d + 1)?;
                for p in &mut out {
                    if p.outcome != "normal" {
                        return Err("jump_in_assignment".into());
                    }
                    match operator.as_str() {
                        "=" => {}
                        "+=" | "-=" => {
                            let left = old.as_ref().ok_or("missing_previous_value")?.num()?;
                            let right = p.last.num()?;
                            p.last = Number(
                                self.c
                                    .define("Int", format!("({} {left} {right})", &operator[..1])),
                            );
                        }
                        _ => return Err("unsupported_assignment".into()),
                    }
                    if *depth > 0 {
                        p.last.num()?;
                        p.record(
                            m,
                            id,
                            "write",
                            &m.arena.bindings[binding.0].name,
                            vec![p.last.clone()],
                        );
                    }
                    p.env.insert(binding.0, p.last.clone());
                }
                return Ok(out);
            }
            Op::Branch { predicate, yes, no } => {
                let (mut a, test) = self.simple(*predicate, s, d)?;
                let Condition(cond) = test else {
                    return Err("non_comparison_guard".into());
                };
                let mut b = a.clone();
                a.guards.push(cond.clone());
                b.guards
                    .push(self.c.define("Bool", format!("(not {cond})")));
                let mut out = self.sequence(yes, a, d + 1)?;
                out.extend(self.sequence(no, b, d + 1)?);
                return Ok(out);
            }
            Op::Group { form, items, .. }
                if matches!(
                    form.as_str(),
                    "parentheses_node" | "statements_node" | "implicit_node"
                ) =>
            {
                return self.sequence(items, s, d + 1);
            }
            Op::Group { form, items, .. }
                if matches!(
                    form.as_str(),
                    "keyword_hash_node" | "hash_node" | "assoc_node"
                ) =>
            {
                let (next, args) = self.args(items, s, d)?;
                s = next;
                Group(form.clone(), args)
            }
            Op::Jump { exit, args } if !self.inside && args.is_empty() => {
                s.outcome = match exit {
                    Exit::Break => "break",
                    Exit::Next => "next",
                    Exit::Return => return Err("nonlocal_return".into()),
                };
                Nil
            }
            Op::Call {
                site,
                receiver,
                args,
                block: None,
                setter: false,
            } if !m.sites[*site].safe => {
                let name = m.sites[*site].name.as_str();
                if let Some(r) = receiver
                    && let Op::Literal { form, text } = &m.arena.exprs[r.0].op
                    && form == "constant_read_node"
                {
                    let Some(h) = self
                        .helper
                        .filter(|h| h.symbol.0 == format!("{text}.{name}"))
                    else {
                        return Err("unresolved_class_method".into());
                    };
                    let (next, actuals) = self.args(args, s, d)?;
                    return self.inline(h, next, actuals, d);
                }
                let (next, recv) = match receiver {
                    Some(r) => self.simple(*r, s, d)?,
                    None if !self.inside => (s, Receiver),
                    None => return Err("implicit_send_in_helper".into()),
                };
                let (next, mut args) = self.args(args, next, d)?;
                s = next;
                match recv {
                    Number(a) if args.len() == 1 => {
                        let b = args[0].num()?;
                        let (op, sort) = match name {
                            "+" => ("+", "Int"),
                            "-" => ("-", "Int"),
                            "<" => ("<", "Bool"),
                            ">" => (">", "Bool"),
                            "<=" => ("<=", "Bool"),
                            ">=" => (">=", "Bool"),
                            "==" => ("=", "Bool"),
                            "!=" => ("distinct", "Bool"),
                            _ => return Err("unsupported_numeric_send".into()),
                        };
                        let v = self.c.define(sort, format!("({op} {a} {b})"));
                        if sort == "Int" {
                            Number(v)
                        } else {
                            Condition(v)
                        }
                    }
                    Item if args.is_empty() && !name.ends_with(['!', '?']) => {
                        let ordinal = s
                            .trace
                            .iter()
                            .filter(|e| e.kind == "read" && e.selector == name)
                            .count();
                        let v = Number(self.c.observation(name, ordinal));
                        s.record(m, id, "read", name, vec![v.clone()]);
                        v
                    }
                    Receiver | Object(_) if !self.inside => {
                        args.insert(0, recv);
                        s.record(m, id, "send", name, args);
                        Object(format!(
                            "send_{}",
                            s.trace.iter().filter(|e| e.kind == "send").count()
                        ))
                    }
                    _ => return Err("unsupported_send".into()),
                }
            }
            _ => {
                return Err(format!(
                    "unsupported_expression {}:{}",
                    m.symbol.0, e.span.line
                ));
            }
        };
        Ok(vec![s])
    }
}
