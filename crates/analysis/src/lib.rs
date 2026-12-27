//! Pure query-time passes. No filesystem, storage or Ruby dependencies.
use ir_core::{Arena, Binding, BindingId, ExprId, Method, Op, ScopeId, Span};
use serde::Serialize;
mod block_flow;
pub mod bulk_write;
pub mod design;
pub use block_flow::{BlockFlow, Provenance, block_flow, provenance};
mod flow;
pub use flow::flow;
pub const ANALYSIS_VERSION: u32 = 17;

#[derive(Serialize)]
pub struct Usage {
    expr: ExprId,
    span: Span,
    scope: ScopeId,
    depth: usize,
    captured: bool,
    access: &'static str,
}
#[derive(Serialize)]
pub struct Local<'a> {
    id: BindingId,
    #[serde(flatten)]
    slot: &'a Binding,
    outer_same_name: Option<BindingId>,
    uses: Vec<Usage>,
}

/// An outer spelling is only a candidate for shadowing (the outer
/// declaration may appear later). Actual use sites always follow Prism.
pub fn bindings(arena: &Arena) -> Vec<Local<'_>> {
    let mut locals: Vec<_> = arena
        .bindings
        .iter()
        .enumerate()
        .map(|(i, slot)| {
            let mut parent = arena.scopes[slot.owner.0].parent;
            let mut outer_same_name = None;
            while let Some(p) = parent {
                let scope = &arena.scopes[p.0];
                outer_same_name = scope
                    .bindings
                    .iter()
                    .copied()
                    .find(|b| arena.bindings[b.0].name == slot.name);
                if outer_same_name.is_some() {
                    break;
                }
                parent = scope.parent;
            }
            Local {
                id: BindingId(i),
                slot,
                outer_same_name,
                uses: vec![],
            }
        })
        .collect();
    for (i, e) in arena.exprs.iter().enumerate() {
        if let Some((b, depth)) = e.op.local() {
            let access = match &e.op {
                Op::Write { operator, .. } if operator != "=" => "read_write",
                Op::Write { .. } | Op::Target { .. } => "write",
                _ => "read",
            };
            locals[b.0].uses.push(Usage {
                expr: ExprId(i),
                span: e.span,
                scope: e.scope,
                depth,
                captured: depth > 0,
                access,
            });
        }
    }
    locals
}

/// This is a lookup key, never a statement about runtime dispatch.
pub fn lexical_target(m: &Method, site: &ir_core::Site) -> Option<ir_core::Symbol> {
    if !matches!(site.receiver.as_deref(), None | Some("self")) {
        return None;
    }
    let s = &m.symbol.0;
    let (pos, _) = s.rmatch_indices(['#', '.']).next()?;
    Some(ir_core::Symbol(format!("{}{}", &s[..=pos], site.name)))
}
