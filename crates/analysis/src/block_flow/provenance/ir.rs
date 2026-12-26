//! One acyclic symbolic value arena per definition. The recurrence is outside the DAG.
use super::super::cfg::Point;
use ir_core::{BindingId, ExprId, ScopeId};
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ValueId(pub usize);

#[derive(Serialize)]
pub struct Value<'a> {
    pub expr: Option<ExprId>,
    pub iteration: Option<u8>,
    #[serde(flatten)]
    pub term: Term<'a>,
}

#[derive(Serialize)]
pub struct Arm {
    pub guard: ValueId,
    pub value: ValueId,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Term<'a> {
    Always,
    Parameter {
        binding: BindingId,
    },
    Nil,
    Item {
        scope: ScopeId,
        binding: BindingId,
        iterator: ExprId,
    },
    Current {
        scope: ScopeId,
        binding: BindingId,
    },
    Literal {
        form: &'a str,
        text: &'a str,
    },
    Field {
        name: &'a str,
    },
    Group {
        form: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        token: Option<&'a str>,
        items: Vec<ValueId>,
    },
    Call {
        name: &'a str,
        receiver: Option<ValueId>,
        args: Vec<ValueId>,
        safe: bool,
        block: Option<ExprId>,
        setter: bool,
    },
    Operator {
        name: &'a str,
        left: ValueId,
        right: ValueId,
    },
    Assignment {
        binding: BindingId,
        input: ValueId,
    },
    Phi {
        arms: Vec<Arm>,
    },
    Test {
        value: ValueId,
        truthy: bool,
    },
    IsNil {
        value: ValueId,
        expected: bool,
    },
    HasItem {
        scope: ScopeId,
        stage: &'static str,
        expected: bool,
    },
    All {
        left: ValueId,
        right: ValueId,
    },
    Any {
        guards: Vec<ValueId>,
    },
}

#[derive(Serialize)]
pub struct Event {
    pub node: Point,
    pub expr: ExprId,
    pub scope: ScopeId,
    pub line: usize,
    pub iteration: Option<u8>,
    pub guard: ValueId,
    pub kind: &'static str,
    pub binding: Option<BindingId>,
    pub value: ValueId,
}

#[derive(Serialize)]
pub struct Slot<'a> {
    pub binding: BindingId,
    pub name: &'a str,
    pub initial: ValueId,
    pub current: ValueId,
    pub next: Option<ValueId>,
    pub after: ValueId,
}

#[derive(Serialize)]
pub struct Outcome {
    pub node: Point,
    pub kind: &'static str,
    pub guard: ValueId,
    pub values: Vec<ValueId>,
}

#[derive(Serialize)]
pub struct Iteration {
    pub index: u8,
    pub guard: ValueId,
    pub inputs: Vec<ValueId>,
    pub outcomes: Vec<Outcome>,
    pub next_guard: Option<ValueId>,
    pub next: Option<Vec<ValueId>>,
}

#[derive(Serialize)]
pub struct Recurrence<'a> {
    pub scope: ScopeId,
    pub call: ExprId,
    pub selector: &'a str,
    pub slots: Vec<Slot<'a>>,
    pub outcomes: Vec<Outcome>,
    pub next_guard: Option<ValueId>,
    pub after_guard: ValueId,
    pub preview: Vec<Iteration>,
    pub preview_limitation: Option<&'static str>,
}

#[derive(Serialize)]
pub struct Report<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_branch: Option<ValueId>,
    pub model: &'static str,
    pub values: Vec<Value<'a>>,
    pub events: Vec<Event>,
    pub loops: Vec<Recurrence<'a>>,
}
