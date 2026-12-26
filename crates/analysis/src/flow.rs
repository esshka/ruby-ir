//! A bounded projection per lexical scope. A block may execute zero or many times.
use ir_core::{BindingId, Exit, ExprId, Method, Op, ScopeId, ScopeKind, Span};
use serde::Serialize;

const MAX_PATHS: usize = 64;
const MAX_DEPTH: usize = 128;
type Paths = Vec<Vec<(usize, bool)>>;
type Bounded<T> = Result<T, &'static str>;

#[derive(Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Variable<'a> {
    Local(BindingId),
    Instance(&'a str),
}
impl<'a> Variable<'a> {
    fn name(self, m: &'a Method) -> &'a str {
        match self {
            Self::Local(id) => &m.arena.bindings[id.0].name,
            Self::Instance(n) => n,
        }
    }
}
#[derive(Serialize)]
struct Step<'a> {
    id: usize,
    expr: ExprId,
    span: Span,
    op: String,
    test: bool,
    guards: Paths,
    reads: Vec<&'a str>,
    write: Option<&'a str>,
    write_ref: Option<Variable<'a>>,
    conditional_write: bool,
    #[serde(skip)]
    vars: Vec<Variable<'a>>,
}
#[derive(Serialize)]
struct Read<'a> {
    consumer: usize,
    variable: &'a str,
    source_ref: Variable<'a>,
    possible_writes: Vec<usize>,
    entry_not_excluded: bool,
}
#[derive(Serialize)]
struct Region<'a> {
    scope: ScopeId,
    kind: ScopeKind,
    status: &'static str,
    limitation: Option<&'static str>,
    steps: Vec<Step<'a>>,
    reads: Vec<Read<'a>>,
}
#[derive(Serialize)]
pub struct Flow<'a> {
    #[serde(flatten)]
    root: Region<'a>,
    blocks: Vec<Region<'a>>,
}

fn union(mut x: Paths, y: Paths) -> Bounded<Paths> {
    if x.len() + y.len() > MAX_PATHS {
        return Err("path_budget");
    }
    x.extend(y);
    Ok(x)
}

struct Projection<'a> {
    m: &'a Method,
    steps: Vec<Step<'a>>,
}
impl<'a> Projection<'a> {
    fn emit(&mut self, id: ExprId, guards: Paths, test: bool) -> Bounded<()> {
        let m = self.m;
        let expr = &m.arena.exprs[id.0];
        let mut vars = vec![];
        let mut write_ref = None;
        let mut conditional_write = false;
        // Descend within the statement, stopping at the block boundary.
        let mut stack = vec![id];
        while let Some(c) = stack.pop() {
            let op = &m.arena.exprs[c.0].op;
            let read = match op {
                Op::Read { binding, .. } => Some(Variable::Local(*binding)),
                Op::IvarRead { name } => Some(Variable::Instance(name)),
                Op::Write { operator, .. } | Op::IvarWrite { operator, .. } => {
                    if c != id {
                        return Err("nested_write");
                    }
                    write_ref = match op {
                        Op::Write { binding, .. } => Some(Variable::Local(*binding)),
                        Op::IvarWrite { name, .. } => Some(Variable::Instance(name)),
                        _ => unreachable!(),
                    };
                    conditional_write = matches!(operator.as_str(), "||=" | "&&=");
                    if operator != "=" { write_ref } else { None }
                }
                Op::Opaque { .. } | Op::Target { .. } => return Err("opaque_expression"),
                Op::Branch { .. } | Op::Jump { .. } if c != id => {
                    return Err("nested_control_flow");
                }
                _ => None,
            };
            if let Some(v) = read
                && !vars.contains(&v)
            {
                vars.push(v);
            }
            stack.extend(op.children().into_iter().rev());
        }
        let op = match &expr.op {
            Op::Jump { exit, .. } => match exit {
                Exit::Return => "return",
                Exit::Next => "next",
                Exit::Break => "break",
            }
            .into(),
            Op::Call { site, .. } => format!("call:{}", m.sites[*site].name),
            Op::Write { operator, .. } | Op::IvarWrite { operator, .. } => {
                format!("write:{operator}")
            }
            Op::Yield { .. } => "yield".into(),
            _ => "expr".into(),
        };
        self.steps.push(Step {
            id: self.steps.len(),
            expr: id,
            span: expr.span,
            op,
            test,
            guards,
            reads: vars.iter().map(|v| v.name(m)).collect(),
            write: write_ref.map(|v| v.name(m)),
            write_ref,
            conditional_write,
            vars,
        });
        Ok(())
    }
    fn split(&mut self, id: ExprId, paths: Paths, depth: usize) -> Bounded<(Paths, Paths)> {
        if depth > MAX_DEPTH {
            return Err("nesting_budget");
        }
        match self.m.arena.exprs[id.0].op {
            Op::And { left, right } => {
                let (yes, no) = self.split(left, paths, depth + 1)?;
                let (t, f) = self.split(right, yes, depth + 1)?;
                Ok((t, union(no, f)?))
            }
            Op::Or { left, right } => {
                let (yes, no) = self.split(left, paths, depth + 1)?;
                let (t, f) = self.split(right, no, depth + 1)?;
                Ok((union(yes, t)?, f))
            }
            Op::Branch { .. } | Op::Jump { .. } => Err("nested_control_flow"),
            _ => {
                let arm = |value| {
                    paths
                        .iter()
                        .map(|g| {
                            let mut v = g.clone();
                            v.push((self.steps.len(), value));
                            v
                        })
                        .collect()
                };
                let pair = (arm(true), arm(false));
                self.emit(id, paths, true)?;
                Ok(pair)
            }
        }
    }
    fn sequence(&mut self, body: &[ExprId], mut paths: Paths, depth: usize) -> Bounded<Paths> {
        if depth > MAX_DEPTH {
            return Err("nesting_budget");
        }
        for &id in body {
            if paths.is_empty() {
                break;
            }
            match &self.m.arena.exprs[id.0].op {
                Op::Branch { predicate, yes, no } => {
                    let (t, f) = self.split(*predicate, paths.clone(), depth + 1)?;
                    let left = self.sequence(yes, t.clone(), depth + 1)?;
                    let right = self.sequence(no, f.clone(), depth + 1)?;
                    if left != t || right != f {
                        paths = union(left, right)?;
                    }
                }
                op => {
                    self.emit(id, paths.clone(), false)?;
                    if matches!(op, Op::Jump { .. }) {
                        paths.clear()
                    }
                }
            }
        }
        Ok(paths)
    }
}

// Compatible guards overapproximate reachability within this region only.
fn sources<'a>(m: &'a Method, steps: &[Step<'a>], id: usize, var: Variable<'a>) -> Read<'a> {
    let incoming = &steps[id].guards;
    let mut result = Read {
        consumer: id,
        variable: var.name(m),
        source_ref: var,
        possible_writes: vec![],
        entry_not_excluded: true,
    };
    for s in steps[..id]
        .iter()
        .rev()
        .filter(|s| s.write_ref == Some(var))
    {
        if !incoming.iter().any(|p| {
            s.guards
                .iter()
                .any(|q| p.iter().all(|(k, v)| !q.contains(&(*k, !*v))))
        }) {
            continue;
        }
        result.possible_writes.push(s.id);
        if !s.conditional_write
            && incoming
                .iter()
                .all(|p| s.guards.iter().any(|q| q.iter().all(|lit| p.contains(lit))))
        {
            result.entry_not_excluded = matches!(var, Variable::Instance(_));
            break;
        }
    }
    result
}
pub fn flow(m: &Method) -> Flow<'_> {
    let region = |i: usize| {
        let scope = &m.arena.scopes[i];
        let mut p = Projection { m, steps: vec![] };
        let limitation = p.sequence(&scope.body, vec![vec![]], 0).err();
        let mut reads = vec![];
        if limitation.is_some() {
            p.steps.clear();
        }
        for s in &p.steps {
            for &v in &s.vars {
                reads.push(sources(m, &p.steps, s.id, v));
            }
        }
        Region {
            scope: ScopeId(i),
            kind: scope.kind,
            status: if limitation.is_some() {
                "unknown"
            } else {
                "local_syntax"
            },
            limitation,
            steps: p.steps,
            reads,
        }
    };
    Flow {
        root: region(0),
        blocks: (1..m.arena.scopes.len()).map(region).collect(),
    }
}
