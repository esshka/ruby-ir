//! Partition expression trees into disjoint regions, then absorb exclusive
//! producers of an iterator receiver using actual reaching definitions.
use super::{Kind, Unit};
use crate::block_flow::reaching::DataFlow;
use crate::design::ir::{Report, Term};
use ir_core::{BindingId, Exit, ExprId, Method, Op};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Partition {
    pub units: Vec<Unit>,
    pub owner: Vec<Option<usize>>,
}

fn direct_write(m: &Method, body: &[ExprId]) -> Option<BindingId> {
    let [id] = body else { return None };
    match &m.arena.exprs[id.0].op {
        Op::Write {
            binding,
            depth: 0,
            operator,
            ..
        } if operator == "=" => Some(*binding),
        _ => None,
    }
}

fn kind(m: &Method, id: ExprId, slots: &BTreeSet<usize>, seeds: &BTreeSet<usize>) -> Kind {
    let a = &m.arena;
    match &a.exprs[id.0].op {
        Op::Branch { yes, no, .. } => {
            let arm = if yes.is_empty() { no } else { yes };
            if (yes.is_empty() || no.is_empty())
                && let [jump] = arm.as_slice()
                && let Op::Jump { exit, .. } = a.exprs[jump.0].op
            {
                return match exit {
                    Exit::Next => Kind::SkipGuard,
                    Exit::Break => Kind::StopGuard,
                    Exit::Return => Kind::ReturnGuard,
                };
            }
            match (direct_write(m, yes), direct_write(m, no)) {
                (Some(x), Some(y)) if x == y => Kind::ValueChoice,
                (Some(_), None) if no.is_empty() => Kind::ConditionalWrite,
                (None, Some(_)) if yes.is_empty() => Kind::ConditionalWrite,
                _ => Kind::BranchControl,
            }
        }
        Op::Write { depth, .. } if *depth > 0 => Kind::CapturedUpdate,
        Op::Write { .. } if seeds.contains(&id.0) => Kind::StateSeed,
        Op::Write { value, .. } if matches!(a.exprs[value.0].op, Op::Branch { .. }) => {
            Kind::ValueChoice
        }
        Op::Write { .. } => Kind::LocalValue,
        Op::IvarWrite { .. } | Op::Call { setter: true, .. } => Kind::StateWrite,
        Op::Call { .. } if slots.contains(&id.0) => Kind::Iteration,
        Op::Call { .. } => Kind::Send,
        Op::Jump { .. } => Kind::Jump,
        Op::Opaque { .. } => Kind::Opaque,
        _ => Kind::Expression,
    }
}

impl Partition {
    fn unit(&mut self, m: &Method, root: ExprId, k: Kind) -> usize {
        let id = self.units.len();
        self.units
            .push(Unit::new(id, k, m.arena.exprs[root.0].scope, root));
        id
    }
    pub fn build(m: &Method, r: Option<&Report<'_>>, flow: Option<&DataFlow>) -> Self {
        let a = &m.arena;
        let mut p = Self {
            units: vec![],
            owner: vec![None; a.exprs.len()],
        };
        let mut iterators = BTreeSet::new();
        let mut seeds = BTreeSet::new();
        if let Some(r) = r {
            for l in &r.loops {
                iterators.insert(l.call.0);
                for slot in &l.slots {
                    let initial = &r.values[slot.initial.0];
                    if let Term::Assignment { binding, .. } = initial.term
                        && binding == slot.binding
                        && let Some(e) = initial.expr
                    {
                        seeds.insert(e.0);
                    }
                }
            }
        }
        let mut stack: Vec<_> = a
            .scopes
            .iter()
            .flat_map(|s| s.body.iter().map(|&e| (e, None)))
            .collect();
        while let Some((id, parent)) = stack.pop() {
            let op = &a.exprs[id.0].op;
            let unit = if let Some(parent) = parent
                && !iterators.contains(&id.0)
            {
                parent
            } else {
                p.unit(m, id, kind(m, id, &iterators, &seeds))
            };
            p.owner[id.0] = Some(unit);
            p.units[unit].expressions.push(id);
            match op {
                Op::Branch { predicate, yes, no }
                    if p.units[unit].kind == Kind::BranchControl
                        && p.units[unit].roots[0] == id =>
                {
                    stack.push((*predicate, Some(unit)));
                    stack.extend(yes.iter().chain(no).map(|&child| (child, None)));
                }
                Op::Call {
                    receiver,
                    args,
                    block,
                    ..
                } if iterators.contains(&id.0) => {
                    if let Some(&recv) = receiver.as_ref() {
                        let src = if iterators.contains(&recv.0) {
                            None
                        } else {
                            Some(p.unit(m, recv, Kind::IterationSource))
                        };
                        stack.push((recv, src));
                    }
                    stack.extend(args.iter().chain(block).map(|&child| (child, Some(unit))));
                }
                _ => stack.extend(op.children().into_iter().map(|c| (c, Some(unit)))),
            }
        }
        if let Some(flow) = flow {
            p.group_sources(m, flow);
        }
        // Index by lexical source order, never by hash iteration or CFG construction order.
        p.units.retain(|unit| !unit.expressions.is_empty());
        let key = |id: &ExprId| (a.exprs[id.0].span.start, id.0);
        for unit in &mut p.units {
            unit.roots.sort_by_key(key);
            unit.expressions.sort_by_key(key);
        }
        p.units.sort_by_key(|u| key(&u.roots[0]));
        for (index, unit) in p.units.iter_mut().enumerate() {
            unit.id = index;
            for e in &unit.expressions {
                p.owner[e.0] = Some(index);
                unit.lines.insert(a.exprs[e.0].span.line);
            }
        }
        p
    }

    fn group_sources(&mut self, m: &Method, data: &DataFlow) {
        let mut users: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for read in &data.reads {
            let Some(to) = self.owner[read.expr.0] else {
                continue;
            };
            for src in &read.sources {
                if let Some(expr) = src.expr
                    && let Some(from) = self.owner[expr.0]
                    && from != to
                {
                    users.entry(from).or_default().insert(to);
                }
            }
        }
        // A definition with two independent consumers must remain visible.
        // Process backwards so a conditional refinement can join its source first.
        let mut order: Vec<_> = users.keys().copied().collect();
        order.sort_by_key(|&i| {
            std::cmp::Reverse(m.arena.exprs[self.units[i].roots[0].0].span.start)
        });
        let mut dest: Vec<_> = (0..self.units.len()).collect();
        for from in order {
            let u = &self.units[from];
            if !matches!(u.kind, Kind::LocalValue | Kind::ConditionalWrite) || u.has_barrier(m) {
                continue;
            }
            let mut targets = users[&from].iter().map(|&id| dest[id]);
            let Some(to) = targets.next() else { continue };
            if to == from
                || targets.any(|i| i != to)
                || self.units[to].kind != Kind::IterationSource
                || u.scope != self.units[to].scope
            {
                continue;
            }
            let roots = std::mem::take(&mut self.units[from].roots);
            let exprs = std::mem::take(&mut self.units[from].expressions);
            self.units[to].roots.extend(roots);
            self.units[to].expressions.extend(exprs);
            dest[from] = to;
        }
    }
}
