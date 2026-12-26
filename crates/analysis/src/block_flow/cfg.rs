use super::{Limitation, Result};
use ir_core::{BindingId, Exit, ExprId, Method, Op, ScopeId, ScopeKind};
use serde::Serialize;

pub type Point = usize;

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action<'a> {
    Entry,
    Exit,
    Read {
        binding: BindingId,
    },
    Write {
        binding: BindingId,
        operator: &'a str,
        value: ExprId,
    },
    Call {
        name: &'a str,
    },
    Test,
    NilTest,
    Next,
    Break,
    Return,
    BlockEntry,
    Latch,
    Resume,
}

#[derive(Serialize)]
pub struct Node<'a> {
    pub id: Point,
    pub scope: ScopeId,
    pub expr: Option<ExprId>,
    pub line: usize,
    #[serde(flatten)]
    pub action: Action<'a>,
    pub reachable: bool,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Continue,
    Truthy,
    Falsy,
    Nil,
    NonNil,
    First,
    Empty,
    Repeat,
    Exhausted,
    Next,
    Break,
    Return,
}

#[derive(Clone, Copy, Serialize)]
pub struct Edge {
    pub from: Point,
    pub to: Point,
    pub kind: Route,
}

#[derive(Serialize)]
pub struct IteratorSite<'a> {
    pub scope: ScopeId,
    pub selector: &'a str,
    pub call: Point,
    pub entry: Point,
    pub latch: Point,
    pub resume: Point,
}

#[derive(Serialize)]
pub struct Graph<'a> {
    pub entry: Point,
    pub exit: Point,
    pub nodes: Vec<Node<'a>>,
    pub edges: Vec<Edge>,
    pub loops: Vec<IteratorSite<'a>>,
    pub model: &'static str,
}

#[derive(Clone, Copy)]
struct Targets {
    latch: Point,
    resume: Point,
}

struct Builder<'a> {
    m: &'a Method,
    graph: Graph<'a>,
    targets: Option<Targets>,
}

pub fn build(m: &Method) -> Result<Graph<'_>> {
    if m.arena.exprs.len() > 8192 {
        return Err(Limitation {
            reason: "expression_budget",
            expr: None,
        });
    }
    // Method entry is after parameter evaluation. Do not invent initial nil
    // for a local that an omitted argument might have initialized.
    let mut defaults: Vec<_> = m.arena.scopes[0]
        .bindings
        .iter()
        .filter_map(|b| m.arena.bindings[b.0].default)
        .collect();
    while let Some(id) = defaults.pop() {
        let op = &m.arena.exprs[id.0].op;
        if matches!(
            op,
            Op::Write { .. }
                | Op::Target { .. }
                | Op::Opaque { .. }
                | Op::Block { .. }
                | Op::Jump { .. }
                | Op::Yield { .. }
        ) {
            return Err(Limitation {
                reason: "method_default_effect",
                expr: Some(id),
            });
        }
        defaults.extend(op.children());
    }
    let mut b = Builder {
        m,
        targets: None,
        graph: Graph {
            entry: 0,
            exit: 1,
            nodes: vec![],
            edges: vec![],
            loops: vec![],
            model: "assumed_synchronous_iteration",
        },
    };
    b.node(None, ScopeId(0), Action::Entry);
    b.node(None, ScopeId(0), Action::Exit);
    let first = b.sequence(&m.arena.scopes[0].body, b.graph.exit, 0)?;
    b.edge(b.graph.entry, first, Route::Continue);
    b.graph.loops.sort_by_key(|l| l.scope.0);
    // An unconditional jump can leave syntactic nodes with no path from entry.
    let mut successors = vec![vec![]; b.graph.nodes.len()];
    for e in &b.graph.edges {
        successors[e.from].push(e.to);
    }
    let mut todo = vec![b.graph.entry];
    while let Some(p) = todo.pop() {
        if !b.graph.nodes[p].reachable {
            b.graph.nodes[p].reachable = true;
            todo.extend(&successors[p]);
        }
    }
    Ok(b.graph)
}

impl<'a> Builder<'a> {
    fn node(&mut self, expr: Option<ExprId>, scope: ScopeId, action: Action<'a>) -> Point {
        let id = self.graph.nodes.len();
        let line = expr.map_or(self.m.span.line, |e| self.m.arena.exprs[e.0].span.line);
        self.graph.nodes.push(Node {
            id,
            scope,
            expr,
            line,
            action,
            reachable: false,
        });
        id
    }
    fn at(&mut self, id: ExprId, action: Action<'a>) -> Point {
        self.node(Some(id), self.m.arena.exprs[id.0].scope, action)
    }
    fn edge(&mut self, from: Point, to: Point, kind: Route) {
        self.graph.edges.push(Edge { from, to, kind });
    }
    fn before(&mut self, id: ExprId, action: Action<'a>, to: Point) -> Point {
        let p = self.at(id, action);
        self.edge(p, to, Route::Continue);
        p
    }
    // Build backwards from a known continuation. Evaluation still runs left to right.
    fn sequence(&mut self, ids: &[ExprId], mut to: Point, depth: usize) -> Result<Point> {
        for &id in ids.iter().rev() {
            to = self.expr(id, to, depth)?;
        }
        Ok(to)
    }
    fn test(&mut self, id: ExprId, yes: Point, no: Point) -> Point {
        let p = self.at(id, Action::Test);
        self.edge(p, yes, Route::Truthy);
        self.edge(p, no, Route::Falsy);
        p
    }
    fn condition(&mut self, id: ExprId, yes: Point, no: Point, depth: usize) -> Result<Point> {
        check_depth(id, depth)?;
        match self.m.arena.exprs[id.0].op {
            Op::And { left, right } => {
                let rhs = self.condition(right, yes, no, depth + 1)?;
                self.condition(left, rhs, no, depth + 1)
            }
            Op::Or { left, right } => {
                let rhs = self.condition(right, yes, no, depth + 1)?;
                self.condition(left, yes, rhs, depth + 1)
            }
            _ => {
                let test = self.test(id, yes, no);
                self.expr(id, test, depth + 1)
            }
        }
    }

    fn expr(&mut self, id: ExprId, to: Point, depth: usize) -> Result<Point> {
        check_depth(id, depth)?;
        let d = depth + 1;
        let unsupported = |reason| Limitation {
            reason,
            expr: Some(id),
        };
        let m = self.m;
        match &m.arena.exprs[id.0].op {
            Op::Read { binding, .. } => Ok(self.before(id, Action::Read { binding: *binding }, to)),
            Op::Write {
                operator, value, ..
            }
            | Op::IvarWrite {
                operator, value, ..
            } => {
                let local = m.arena.exprs[id.0].op.local().map(|(b, _)| b);
                let store = match local {
                    Some(binding) => self.before(
                        id,
                        Action::Write {
                            binding,
                            operator,
                            value: *value,
                        },
                        to,
                    ),
                    None => to,
                };
                let rhs = self.expr(*value, store, d)?;
                let next = match operator.as_str() {
                    "||=" => self.test(id, to, rhs),
                    "&&=" => self.test(id, rhs, to),
                    _ => rhs,
                };
                // A compound assignment reads the old slot before evaluating the RHS.
                match local {
                    Some(binding) if operator != "=" => {
                        Ok(self.before(id, Action::Read { binding }, next))
                    }
                    _ => Ok(next),
                }
            }
            Op::Call {
                site,
                receiver,
                args,
                block,
                ..
            } => {
                let site = &m.sites[*site];
                let call = self.at(id, Action::Call { name: &site.name });
                if let Some(block) = block {
                    let Op::Block { child } = m.arena.exprs[block.0].op else {
                        return Err(unsupported("block_argument"));
                    };
                    if !matches!(
                        site.name.as_str(),
                        "each"
                            | "each_with_index"
                            | "each_with_object"
                            | "find_each"
                            | "map"
                            | "filter_map"
                            | "flat_map"
                            | "select"
                            | "reject"
                            | "times"
                    ) {
                        return Err(unsupported("unmodeled_block_call"));
                    }
                    let scope = &m.arena.scopes[child.0];
                    if scope.kind != ScopeKind::Block
                        || scope
                            .bindings
                            .iter()
                            .any(|b| m.arena.bindings[b.0].default.is_some())
                    {
                        return Err(unsupported("block_parameters"));
                    }
                    let entry = self.node(Some(*block), child, Action::BlockEntry);
                    let latch = self.node(Some(*block), child, Action::Latch);
                    let resume = self.before(id, Action::Resume, to);
                    self.edge(call, entry, Route::First);
                    self.edge(call, resume, Route::Empty);
                    self.edge(latch, entry, Route::Repeat);
                    self.edge(latch, resume, Route::Exhausted);
                    self.graph.loops.push(IteratorSite {
                        scope: child,
                        selector: &site.name,
                        call,
                        entry,
                        latch,
                        resume,
                    });
                    let outer = self.targets.replace(Targets { latch, resume });
                    let body = self.sequence(&scope.body, latch, d)?;
                    self.targets = outer;
                    self.edge(entry, body, Route::Continue);
                } else {
                    self.edge(call, to, Route::Continue);
                }
                let mut first = self.sequence(args, call, d)?;
                if site.safe {
                    let check = self.at(id, Action::NilTest);
                    self.edge(check, to, Route::Nil);
                    self.edge(check, first, Route::NonNil);
                    first = check;
                }
                match receiver {
                    Some(r) => self.expr(*r, first, d),
                    None => Ok(first),
                }
            }
            Op::Branch { predicate, yes, no } => {
                let t = self.sequence(yes, to, d)?;
                let f = self.sequence(no, to, d)?;
                self.condition(*predicate, t, f, d)
            }
            Op::And { left, right } => {
                let rhs = self.expr(*right, to, d)?;
                self.condition(*left, rhs, to, d)
            }
            Op::Or { left, right } => {
                let rhs = self.expr(*right, to, d)?;
                self.condition(*left, to, rhs, d)
            }
            Op::Jump { exit, args } => {
                let (action, target, route) = match exit {
                    Exit::Return => (Action::Return, self.graph.exit, Route::Return),
                    Exit::Next => (
                        Action::Next,
                        self.targets
                            .ok_or_else(|| unsupported("next_outside_block"))?
                            .latch,
                        Route::Next,
                    ),
                    Exit::Break => (
                        Action::Break,
                        self.targets
                            .ok_or_else(|| unsupported("break_outside_block"))?
                            .resume,
                        Route::Break,
                    ),
                };
                let jump = self.at(id, action);
                self.edge(jump, target, route);
                self.sequence(args, jump, d)
            }
            Op::Literal { .. } | Op::IvarRead { .. } => Ok(to),
            Op::Group { items, .. } => self.sequence(items, to, d),
            Op::Block { .. } => Err(unsupported("detached_block_or_lambda")),
            Op::Yield { .. } => Err(unsupported("dynamic_yield")),
            Op::Opaque { .. } | Op::Target { .. } => Err(unsupported("opaque_expression")),
        }
    }
}

fn check_depth(id: ExprId, depth: usize) -> Result<()> {
    if depth > 128 {
        Err(Limitation {
            reason: "nesting_budget",
            expr: Some(id),
        })
    } else {
        Ok(())
    }
}
