//! Recheck the selected-row protocol using the re-parsed IR, independently
//! of source indentation or generated expression numbers.
use super::{Side, Strategy};
use ir_core::{BindingId, Exit, ExprId, Method, Op, Role};

fn local(m: &Method, name: &str, scope: usize) -> Option<BindingId> {
    m.arena.scopes[scope]
        .bindings
        .iter()
        .copied()
        .find(|&b| m.arena.bindings[b.0].name == name)
}

fn read(m: &Method, id: ExprId, slot: BindingId) -> bool {
    matches!(m.arena.exprs[id.0].op,Op::Read{binding,..} if binding==slot)
}

fn member<'a>(m: &'a Method, id: ExprId, name: &str, receiver: BindingId) -> Option<&'a [ExprId]> {
    let Op::Call {
        site,
        receiver: Some(r),
        args,
        block: None,
        setter: false,
    } = &m.arena.exprs[id.0].op
    else {
        return None;
    };
    let call = &m.sites[*site];
    (call.name == name && !call.safe && read(m, *r, receiver)).then_some(args)
}

fn arm<'a>(
    m: &'a Method,
    id: ExprId,
    op: &str,
    n: BindingId,
    start: BindingId,
) -> Option<&'a [ExprId]> {
    let Op::Branch { predicate, yes, no } = &m.arena.exprs[id.0].op else {
        return None;
    };
    let [arg] = member(m, *predicate, op, n)? else {
        return None;
    };
    (no.is_empty() && read(m, *arg, start)).then_some(yes)
}

fn protocol(m: &Method, s: &Side, strategy: Strategy) -> Option<()> {
    let a = &m.arena;
    let n = local(m, &s.counter, 0)?;
    let start = local(m, &s.params[1], 0)?;
    let csv = local(m, &s.collection, 0)?;
    let scan = a.scopes[0].body.iter().find_map(|id| {
        let Op::Call {
            site,
            receiver: Some(r),
            ref args,
            block: Some(b),
            setter: false,
        } = a.exprs[id.0].op
        else {
            return None;
        };
        let Op::Block { child } = a.exprs[b.0].op else {
            return None;
        };
        (read(m, r, csv) && args.is_empty() && m.sites[site].name == "each" && !m.sites[site].safe)
            .then_some(child)
    })?;
    let [row] = a.scopes[scan.0].bindings.as_slice() else {
        return None;
    };
    if a.bindings[row.0].role != Role::Parameter {
        return None;
    }
    let [inc, skip, select] = a.scopes[scan.0].body.as_slice() else {
        return None;
    };
    let Op::Write {
        binding,
        operator,
        value,
        depth: 1,
    } = &a.exprs[inc.0].op
    else {
        return None;
    };
    if *binding != n
        || operator != "+="
        || !matches!(&a.exprs[value.0].op,Op::Literal{text,..} if text=="1")
    {
        return None;
    }
    let [next] = arm(m, *skip, "<", n, start)? else {
        return None;
    };
    let [operation, stop] = arm(m, *select, "==", n, start)? else {
        return None;
    };
    if !matches!(&a.exprs[next.0].op,Op::Jump{exit:Exit::Next,args} if args.is_empty())
        || !matches!(&a.exprs[stop.0].op,Op::Jump{exit:Exit::Break,args} if args.is_empty())
    {
        return None;
    }
    let result = local(m, &s.result, 0);
    let args = match strategy {
        Strategy::ProjectionStrategy => {
            member(m, *operation, "append", *a.scopes[0].bindings.first()?)?
        }
        Strategy::ReturnRow => member(m, *operation, "<<", result?)?,
        _ => {
            let Op::Yield { args } = &a.exprs[operation.0].op else {
                return None;
            };
            args.as_slice()
        }
    };
    let valid = match (strategy, args) {
        (Strategy::ProjectionStrategy | Strategy::ExtractMethod, [r, item]) => {
            read(m, *r, result?) && read(m, *item, *row)
        }
        (Strategy::ReaderObject | Strategy::ReturnRow | Strategy::YieldRow, [item]) => {
            read(m, *item, *row)
        }
        _ => false,
    };
    valid.then_some(())
}

pub fn preserves_protocol(m: &Method, s: &Side, strategy: Strategy) -> bool {
    protocol(m, s, strategy).is_some()
}
