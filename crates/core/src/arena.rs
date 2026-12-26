//! IDs are zero-based slots within one definition. Edges point backwards.
use super::{Method, Span};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

macro_rules! slot {
    ($name:ident) => {
        #[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub usize);
    };
}
slot!(ExprId);
slot!(ScopeId);
slot!(BindingId);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Arena {
    pub exprs: Vec<Expr>,
    pub scopes: Vec<Scope>,
    pub bindings: Vec<Binding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scope {
    /// Absent in older v2 snapshots. Distinguishes positional and keyword signatures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_source: Option<String>,
    pub kind: ScopeKind,
    pub parent: Option<ScopeId>,
    pub bindings: Vec<BindingId>,
    pub body: Vec<ExprId>,
}
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    Method,
    Block,
    Lambda,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Binding {
    pub owner: ScopeId,
    pub name: String,
    pub role: Role,
    pub default: Option<ExprId>,
}
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Parameter,
    BlockLocal,
    Local,
    Numbered,
    It,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Expr {
    pub span: Span,
    pub scope: ScopeId,
    pub op: Op,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Op {
    Read {
        binding: BindingId,
        depth: usize,
    },
    Write {
        binding: BindingId,
        depth: usize,
        operator: String,
        value: ExprId,
    },
    Target {
        binding: BindingId,
        depth: usize,
    },
    IvarRead {
        name: String,
    },
    IvarWrite {
        name: String,
        operator: String,
        value: ExprId,
    },
    Call {
        site: usize,
        receiver: Option<ExprId>,
        args: Vec<ExprId>,
        block: Option<ExprId>,
        setter: bool,
    },
    Block {
        child: ScopeId,
    },
    Branch {
        predicate: ExprId,
        yes: Vec<ExprId>,
        no: Vec<ExprId>,
    },
    And {
        left: ExprId,
        right: ExprId,
    },
    Or {
        left: ExprId,
        right: ExprId,
    },
    Jump {
        exit: Exit,
        args: Vec<ExprId>,
    },
    Yield {
        args: Vec<ExprId>,
    },
    Literal {
        form: String,
        text: String,
    },
    Group {
        form: String,
        /// Meaning outside the items: range operator, constant name, regex flags, heredoc tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        items: Vec<ExprId>,
    },
    Opaque {
        prism_kind: String,
        children: Vec<ExprId>,
    },
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exit {
    Return,
    Next,
    Break,
}

impl Op {
    /// Lexical children only. Entering a block requires an explicit scope hop.
    pub fn children(&self) -> Vec<ExprId> {
        match self {
            Self::Call {
                receiver,
                args,
                block,
                ..
            } => receiver.iter().chain(args).chain(block).copied().collect(),
            Self::Write { value, .. } | Self::IvarWrite { value, .. } => vec![*value],
            Self::And { left, right } | Self::Or { left, right } => vec![*left, *right],
            Self::Branch { predicate, yes, no } => std::iter::once(predicate)
                .chain(yes)
                .chain(no)
                .copied()
                .collect(),
            Self::Group { items, .. }
            | Self::Jump { args: items, .. }
            | Self::Yield { args: items }
            | Self::Opaque {
                children: items, ..
            } => items.clone(),
            _ => vec![],
        }
    }

    pub fn local(&self) -> Option<(BindingId, usize)> {
        match *self {
            Self::Read { binding, depth }
            | Self::Write { binding, depth, .. }
            | Self::Target { binding, depth } => Some((binding, depth)),
            _ => None,
        }
    }
}

impl Method {
    /// Check both the worker boundary and records read from the on-disk cache.
    pub fn validate(&self) -> Result<()> {
        let a = &self.arena;
        ensure!(
            !self.symbol.0.is_empty() && !a.scopes.is_empty(),
            "missing method root"
        );
        let mut owners = vec![None; a.scopes.len()];
        let mut declared = vec![false; a.bindings.len()];
        let mut linked = vec![false; a.exprs.len()];
        let mut sites = vec![false; self.sites.len()];
        let mut partial = false;
        let mut link = |id: ExprId, scope: ScopeId, limit: usize| -> Result<()> {
            ensure!(
                id.0 < limit && a.exprs[id.0].scope == scope && !linked[id.0],
                "invalid expression edge {id:?}"
            );
            linked[id.0] = true;
            Ok(())
        };
        for (i, e) in a.exprs.iter().enumerate() {
            ensure!(e.scope.0 < a.scopes.len(), "invalid expression scope");
            for c in e.op.children() {
                link(c, e.scope, i)?;
            }
            if let Some((b, depth)) = e.op.local() {
                let slot = a.bindings.get(b.0).context("invalid binding")?;
                let mut id = e.scope;
                ensure!(depth <= id.0, "invalid depth");
                for _ in 0..depth {
                    id = a
                        .scopes
                        .get(id.0)
                        .and_then(|s| s.parent)
                        .context("invalid lexical parent")?;
                }
                ensure!(slot.owner == id, "binding depth mismatch");
            }
            match &e.op {
                Op::Block { child } => {
                    let scope = a.scopes.get(child.0).context("invalid block scope")?;
                    ensure!(
                        scope.parent == Some(e.scope) && owners[child.0].replace(i).is_none(),
                        "bad block owner"
                    );
                }
                Op::Call { site, .. } => {
                    ensure!(*site < sites.len() && !sites[*site], "invalid call site");
                    sites[*site] = true;
                }
                Op::Opaque { .. } => partial = true,
                _ => {}
            }
        }
        for (i, s) in a.scopes.iter().enumerate() {
            let limit = if i == 0 {
                ensure!(
                    s.parent.is_none() && s.kind == ScopeKind::Method,
                    "invalid method scope"
                );
                a.exprs.len()
            } else {
                ensure!(
                    s.parent.is_some_and(|p| p.0 < i) && s.kind != ScopeKind::Method,
                    "invalid scope parent"
                );
                owners[i].context("missing block expression")?
            };
            for &id in &s.body {
                link(id, ScopeId(i), limit)?;
            }
            let mut names = std::collections::HashSet::new();
            for &b in &s.bindings {
                let slot = a.bindings.get(b.0).context("invalid declaration")?;
                ensure!(
                    slot.owner == ScopeId(i) && !declared[b.0] && names.insert(&slot.name),
                    "bad declaration"
                );
                declared[b.0] = true;
                if let Some(d) = slot.default {
                    link(d, ScopeId(i), limit)?;
                }
            }
        }
        ensure!(
            partial == self.limitation.is_some(),
            "wrong limitation flag"
        );
        ensure!(
            declared.into_iter().chain(linked).chain(sites).all(|v| v),
            "orphaned arena record"
        );
        Ok(())
    }
}
