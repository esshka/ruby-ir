//! Scope-aware ordered terms. Structural identity excludes spelling of locals,
//! expression IDs and source positions. The occurrence tree keeps these links.
use ir_core::{BindingId, ExprId, Method, Op, Role, ScopeId, ScopeKind};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) type Result<T> = std::result::Result<T, &'static str>;
pub(super) type Id = usize;
#[derive(Serialize)]
pub(super) struct Term {
    pub head: Value,
    pub children: Vec<Id>,
}

#[derive(Default)]
pub(super) struct Arena {
    terms: Vec<Term>,
    ids: BTreeMap<(String, Vec<Id>), Id>,
}

impl Arena {
    pub fn intern(&mut self, head: Value, children: Vec<Id>) -> Id {
        let key = (head.to_string(), children.clone());
        *self.ids.entry(key).or_insert_with(|| {
            let id = self.terms.len();
            self.terms.push(Term { head, children });
            id
        })
    }
    pub fn head(&self, id: Id) -> &Value {
        &self.terms[id].head
    }
    /// Replace the holes below `root` and share the terms that already exist.
    pub fn substitute(&mut self, root: Id, fill: impl Fn(usize) -> Id) -> Id {
        let mut mapped = vec![];
        for id in 0..=root {
            let Term { head, children } = &self.terms[id];
            if head["kind"] == "hole" {
                mapped.push(fill(head["id"].as_u64().expect("hole id") as usize));
            } else {
                let (head, children) =
                    (head.clone(), children.iter().map(|&c| mapped[c]).collect());
                mapped.push(self.intern(head, children));
            }
        }
        mapped[root]
    }
    /// The term that holds the ordered body of a scope.
    pub fn body(&self, scope: Id) -> &Value {
        self.head(*self.terms[scope].children.last().expect("method body"))
    }
    pub fn children(&self, id: Id) -> impl DoubleEndedIterator<Item = Id> + ExactSizeIterator {
        self.terms[id].children.iter().copied()
    }
    pub fn into_terms(self) -> Vec<Term> {
        self.terms
    }
}

pub(super) struct Tree {
    pub term: Id,
    pub expr: Option<ExprId>,
    pub scope: ScopeId,
    pub children: Vec<Tree>,
}

impl Tree {
    fn build(
        arena: &mut Arena,
        head: Value,
        expr: Option<ExprId>,
        scope: ScopeId,
        children: Vec<Self>,
    ) -> Self {
        let term = arena.intern(head, children.iter().map(|c| c.term).collect());
        Self {
            term,
            expr,
            scope,
            children,
        }
    }
    pub fn at(&self, m: &Method) -> Value {
        json!({"scope":self.scope,"expr":self.expr,"line":self.expr.map(|e|m.arena.exprs[e.0].span.line)})
    }
}

struct Lower<'a> {
    m: &'a Method,
    arena: &'a mut Arena,
    slots: Vec<usize>,
}

// Parameter roles alone cannot distinguish a positional argument from a
// keyword argument. Accept only signatures reproduced by the simple grammar.
fn signature(m: &Method, id: ScopeId) -> Result<Value> {
    let s = &m.arena.scopes[id.0];
    if s.kind == ScopeKind::Lambda {
        return Err("lambda_scope");
    }
    let mut params = vec![];
    let mut slots = vec![];
    for b in &s.bindings {
        let slot = &m.arena.bindings[b.0];
        slots.push(json!({"role":slot.role,"default":slot.default.is_some()}));
        match slot.role {
            Role::Local => continue,
            Role::Parameter => {}
            _ => return Err("unsupported_parameter_kind"),
        }
        let mut p = slot.name.clone();
        if let Some(e) = slot.default {
            let Op::Literal { text, .. } = &m.arena.exprs[e.0].op else {
                return Err("nonliteral_default");
            };
            p.push('=');
            p.push_str(text);
        }
        params.push(p);
    }
    let src = s
        .parameter_source
        .as_deref()
        .ok_or("missing_parameter_source")?
        .trim();
    let src = if s.kind == ScopeKind::Block && !src.is_empty() {
        src.strip_prefix('|')
            .and_then(|v| v.strip_suffix('|'))
            .ok_or("unsupported_parameters")?
    } else {
        src
    };
    if src.split_whitespace().collect::<String>()
        != params.join(",").split_whitespace().collect::<String>()
    {
        return Err("unsupported_parameters");
    }
    Ok(json!({"kind":"scope","scope_kind":s.kind,"slots":slots}))
}

impl Lower<'_> {
    fn scope(&mut self, id: ScopeId, depth: usize) -> Result<Tree> {
        let scope = &self.m.arena.scopes[id.0];
        let head = signature(self.m, id)?;
        let mut children = vec![];
        for binding in &scope.bindings {
            if let Some(e) = self.m.arena.bindings[binding.0].default {
                children.push(self.expr(e, depth + 1)?);
            }
        }
        let mut body = vec![];
        for &e in &scope.body {
            body.push(self.expr(e, depth + 1)?);
        }
        children.push(Tree::build(
            self.arena,
            json!({"kind":"sequence"}),
            None,
            id,
            body,
        ));
        Ok(Tree::build(self.arena, head, None, id, children))
    }

    fn slot(&self, b: BindingId) -> usize {
        self.slots[b.0]
    }

    fn expr(&mut self, id: ExprId, level: usize) -> Result<Tree> {
        if level > 64 {
            return Err("pattern_depth_budget");
        }
        let e = &self.m.arena.exprs[id.0];
        let mut children = vec![];
        for child in e.op.children() {
            children.push(self.expr(child, level + 1)?);
        }
        let head = match &e.op {
            Op::Block { child } => {
                children.push(self.scope(*child, level + 1)?);
                json!({"kind":"block"})
            }
            Op::Read { binding, depth } => {
                json!({"kind":"read","slot":self.slot(*binding),"depth":depth})
            }
            Op::Write {
                binding,
                depth,
                operator,
                ..
            } => {
                json!({"kind":"write","slot":self.slot(*binding),"depth":depth,"operator":operator})
            }
            Op::Target { binding, depth } => {
                json!({"kind":"target","slot":self.slot(*binding),"depth":depth})
            }
            Op::IvarWrite { name, operator, .. } => {
                json!({"kind":"ivar_write","name":name,"operator":operator})
            }
            Op::IvarRead { name } => json!({"kind":"ivar_read","name":name}),
            Op::Call {
                site,
                receiver,
                args,
                block,
                setter,
            } => {
                let call = &self.m.sites[*site];
                json!({"kind":"call","selector":call.name,"receiver":receiver.is_some(),"arity":args.len(),"block":block.is_some(),"safe":call.safe,"setter":setter})
            }
            Op::Branch { yes, no, .. } => json!({"kind":"branch","yes":yes.len(),"no":no.len()}),
            Op::And { .. } => json!({"kind":"and"}),
            Op::Or { .. } => json!({"kind":"or"}),
            Op::Jump { exit, .. } => json!({"kind":"jump","exit":exit}),
            Op::Yield { .. } => json!({"kind":"yield"}),
            Op::Literal { form, text } => json!({"kind":"literal","form":form,"text":text}),
            Op::Group { form, token, .. } => match token {
                Some(token) => json!({"kind":"group","form":form,"token":token}),
                None => json!({"kind":"group","form":form}),
            },
            Op::Opaque { .. } => return Err("opaque_expression"),
        };
        Ok(Tree::build(self.arena, head, Some(id), e.scope, children))
    }
}

pub(super) fn lower(m: &Method, arena: &mut Arena) -> Result<Tree> {
    if m.limitation.is_some() {
        return Err("opaque_expression");
    }
    if m.arena.exprs.len() > 4096 {
        return Err("pattern_expression_budget");
    }
    let mut slots = vec![0; m.arena.bindings.len()];
    for scope in &m.arena.scopes {
        for (i, b) in scope.bindings.iter().enumerate() {
            slots[b.0] = i;
        }
    }
    Lower { m, arena, slots }.scope(ScopeId(0), 0)
}

// A presentation of the common tree, never a Ruby code generator. Names
// are recovered at each occurrence because interned reads are scope-relative.
pub(super) fn outline(m: &Method, arena: &Arena, root: Id, source: &Tree) -> Vec<String> {
    let a = &m.arena;
    let mut out = vec![];
    let mut work = vec![(root, source, 0usize)];
    while let Some((id, node, level)) = work.pop() {
        let head = arena.head(id);
        let kind = head["kind"].as_str().expect("term kind");
        let text = |key: &str| head[key].as_str().unwrap_or("");
        let label = match kind {
            "hole" => format!("H{}", head["id"]),
            "scope" => {
                let args: Vec<_> = a.scopes[node.scope.0]
                    .bindings
                    .iter()
                    .map(|b| &a.bindings[b.0])
                    .filter(|b| b.role == Role::Parameter)
                    .map(|b| format!("{}{}", b.name, if b.default.is_some() { "=?" } else { "" }))
                    .collect();
                format!("{}({})", text("scope_kind"), args.join(", "))
            }
            "read" | "write" | "target" => {
                let e = node.expr.expect("binding site");
                let (b, _) = a.exprs[e.0].op.local().expect("binding");
                let op = text("operator");
                format!("{kind} {} {op}", a.bindings[b.0].name)
                    .trim_end()
                    .to_owned()
            }
            "literal" => text("text").to_owned(),
            "call" => format!(
                "call {}{}",
                if head["safe"] == true { "&." } else { "" },
                text("selector")
            ),
            "jump" => text("exit").to_owned(),
            "branch" => format!("branch (then {}, else {})", head["yes"], head["no"]),
            "group" => format!("{} {}", text("form"), text("token"))
                .trim_end()
                .to_owned(),
            "ivar_read" | "ivar_write" => format!("{kind} {}", text("name")),
            _ => kind.to_owned(),
        };
        out.push(format!(
            "{}{}",
            "  ".repeat(level),
            label.replace('\n', "\\n").replace('\r', "\\r")
        ));
        for (child, origin) in arena.children(id).zip(&node.children).rev() {
            work.push((child, origin, level + 1));
        }
    }
    out
}
