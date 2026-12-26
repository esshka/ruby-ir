//! Interpreter for validated row-selection programs. No renderer or strategy
//! metadata enters the machine. The only external sends are the loader and
//! the iterator protocol. Unrecognized instructions stop verification.
use super::{Input, Observation, Profile};
use ir_core::{Exit, ExprId, Method, Op, Role, ScopeId};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone)]
enum Val {
    Nil,
    Bool(bool),
    Int(i64),
    File,
    Separator,
    Atom(String),
    Array(usize),
    Source,
    Row(usize),
    Cell(usize, usize),
    Constant(String),
    Reader(String),
}
use Val::*;

enum Stop {
    Jump(Exit),
    Raise(&'static str),
    Unknown(&'static str),
}
use Stop::Unknown;
type Eval<T = Val> = Result<T, Stop>;

#[derive(Clone, Copy)]
struct Block {
    frame: usize,
    scope: ScopeId,
}

struct Frame<'a> {
    method: &'a Method,
    slots: Vec<Option<Val>>,
    block: Option<Block>,
}

struct Machine<'a> {
    methods: &'a [&'a Method],
    owner: &'a str,
    loader: &'a str,
    input: Input,
    profile: Profile,
    frames: Vec<Frame<'a>>,
    heap: Vec<Vec<Val>>,
    // Only a single fresh reader is supported per invocation.
    reader: Option<BTreeMap<String, Val>>,
    active: Option<usize>,
    path: Vec<&'static str>,
    events: Vec<Value>,
    late: bool,
    origin: Value,
    access: Value,
    budget: usize,
}

impl<'a> Machine<'a> {
    fn snapshot(&self, value: &Val, depth: usize) -> Eval<Value> {
        if depth > 32 {
            return Err(Unknown("recursive_or_deep_result"));
        }
        Ok(match value {
            Int(n) => json!(n),
            Atom(text) => json!({"literal":text}),
            Cell(row, col) => json!({"cell":[row,col]}),
            Array(i) => Value::Array(
                self.heap[*i]
                    .iter()
                    .map(|v| self.snapshot(v, depth + 1))
                    .collect::<Eval<_>>()?,
            ),
            Row(_) => return Err(Unknown("row_escapes_entry")),
            _ => return Err(Unknown("unsupported_result")),
        })
    }

    fn invoke(&mut self, symbol: &str, args: &[Val], block: Option<Block>) -> Eval {
        let method = self
            .methods
            .iter()
            .copied()
            .find(|m| m.symbol.0 == symbol)
            .ok_or(Unknown("unresolved_dispatch"))?;
        if self.frames.iter().any(|f| f.method.symbol == method.symbol) {
            return Err(Unknown("recursive_dispatch"));
        }
        let frame = self.frames.len();
        self.frames.push(Frame {
            method,
            slots: vec![None; method.arena.bindings.len()],
            block,
        });
        let result = self.enter(
            Block {
                frame,
                scope: ScopeId(0),
            },
            args,
        );
        self.frames.pop();
        result
    }

    fn enter(&mut self, block: Block, args: &[Val]) -> Eval {
        let frame = &mut self.frames[block.frame];
        let a = &frame.method.arena;
        let scope = &a.scopes[block.scope.0];
        let mut inputs = args.iter();
        for b in &scope.bindings {
            frame.slots[b.0] = match a.bindings[b.0].role {
                Role::Parameter => Some(inputs.next().ok_or(Unknown("missing_argument"))?.clone()),
                Role::Local => None,
                _ => return Err(Unknown("unsupported_binding")),
            };
        }
        if inputs.next().is_some() {
            return Err(Unknown("extra_argument"));
        }
        self.sequence(block.frame, &scope.body)
    }

    fn sequence(&mut self, f: usize, ids: &[ExprId]) -> Eval {
        let mut last = Nil;
        for &id in ids {
            last = self.expr(f, id)?;
        }
        Ok(last)
    }

    fn values(&mut self, f: usize, ids: &[ExprId]) -> Eval<Vec<Val>> {
        ids.iter().map(|&id| self.expr(f, id)).collect()
    }

    fn expr(&mut self, f: usize, id: ExprId) -> Eval {
        self.budget = self
            .budget
            .checked_sub(1)
            .ok_or(Unknown("execution_budget"))?;
        let m = self.frames[f].method;
        match &m.arena.exprs[id.0].op {
            Op::Read { binding, .. } => self.frames[f].slots[binding.0]
                .clone()
                .ok_or(Unknown("unbound_read")),
            Op::Write {
                binding,
                operator,
                value,
                ..
            } => {
                let rhs = self.expr(f, *value)?;
                let slot = &mut self.frames[f].slots[binding.0];
                let v = match (operator.as_str(), &slot, rhs) {
                    ("=", _, v) => v,
                    ("+=", Some(Int(n)), Int(d)) => {
                        Int(n.checked_add(d).ok_or(Unknown("overflow"))?)
                    }
                    _ => return Err(Unknown("unsupported_assignment")),
                };
                *slot = Some(v.clone());
                Ok(v)
            }
            Op::IvarWrite {
                name,
                operator,
                value,
            } if operator == "=" && m.symbol.0.ends_with("#initialize") => {
                let v = self.expr(f, *value)?;
                self.reader
                    .as_mut()
                    .ok_or(Unknown("missing_reader"))?
                    .insert(name.clone(), v.clone());
                Ok(v)
            }
            Op::IvarRead { name } if m.symbol.0.ends_with("#each") => self
                .reader
                .as_ref()
                .and_then(|fields| fields.get(name))
                .cloned()
                .ok_or(Unknown("missing_field")),
            Op::Literal { form, text } => match form.as_str() {
                "integer_node" => text
                    .parse()
                    .map(Int)
                    .map_err(|_| Unknown("unsupported_integer")),
                "constant_read_node" => Ok(Constant(text.clone())),
                "string_node" | "symbol_node" | "float_node" | "nil_node" | "false_node"
                | "true_node" => Ok(Atom(text.clone())),
                _ => Err(Unknown("unsupported_literal")),
            },
            Op::Group { form, items, .. } if form == "array_node" => {
                let values = self.values(f, items)?;
                self.heap.push(values);
                Ok(Array(self.heap.len() - 1))
            }
            Op::Branch { predicate, yes, no } => match self.expr(f, *predicate)? {
                Bool(test) => self.sequence(f, if test { yes } else { no }),
                _ => Err(Unknown("unsupported_condition")),
            },
            Op::Jump { exit, args } if args.is_empty() => Err(Stop::Jump(*exit)),
            Op::Yield { args } => {
                let block = self.frames[f].block.ok_or(Unknown("missing_block"))?;
                let values = self.values(f, args)?;
                if values.iter().any(|v| matches!(v, Row(_))) {
                    self.path.push("yield");
                }
                self.enter(block, &values)
            }
            Op::Call {
                site,
                receiver,
                args,
                block,
                setter: false,
            } if !m.sites[*site].safe => {
                let receiver = receiver.map(|r| self.expr(f, r)).transpose()?;
                let args = self.values(f, args)?;
                let body = match block {
                    None => None,
                    Some(b) => match m.arena.exprs[b.0].op {
                        Op::Block { child } => Some(Block {
                            frame: f,
                            scope: child,
                        }),
                        _ => return Err(Unknown("unsupported_block")),
                    },
                };
                let location =
                    || json!({"symbol":m.symbol,"expr":id,"line":m.arena.exprs[id.0].span.line});
                match receiver {
                    Some(Source) => self.origin = location(),
                    Some(Row(_)) => self.access = location(),
                    _ => {}
                }
                self.send(receiver, &m.sites[*site].name, &args, body)
            }
            _ => Err(Unknown("unsupported_instruction")),
        }
    }

    fn send(
        &mut self,
        receiver: Option<Val>,
        name: &str,
        args: &[Val],
        block: Option<Block>,
    ) -> Eval {
        match (receiver, name, args, block) {
            (None, n, [File, Separator], None) if n == self.loader => {
                self.events.push(json!(["load", "file", "separator"]));
                if self.input.fault == "load" {
                    return Err(Stop::Raise("load_error"));
                }
                Ok(Source)
            }
            (None, n, _, _) if n != self.loader => {
                self.invoke(&format!("{}#{n}", self.owner), args, block)
            }
            (Some(Constant(class)), "new", _, None) if self.reader.is_none() => {
                self.reader = Some(BTreeMap::new());
                self.invoke(&format!("{}::{class}#initialize", self.owner), args, None)?;
                Ok(Reader(class))
            }
            (Some(Reader(class)), "each", [], Some(_)) => {
                self.invoke(&format!("{}::{class}#each", self.owner), args, block)
            }
            (Some(Constant(class)), n, _, None) => {
                if args.iter().any(|v| matches!(v, Row(_))) {
                    self.path.push("pass_argument");
                }
                self.invoke(&format!("{}::{class}.{n}", self.owner), args, None)
            }
            (Some(Int(n)), "<", [Int(start)], None) => Ok(Bool(n < *start)),
            (Some(Int(n)), "==", [Int(start)], None) => Ok(Bool(n == *start)),
            (Some(Array(i)), "<<", [v], None) => {
                if matches!(v, Row(_)) {
                    self.path.push("buffer");
                }
                self.heap[i].push(v.clone());
                Ok(Array(i))
            }
            (Some(Array(i)), "each", [], Some(body)) => {
                for row in self.heap[i].clone() {
                    if matches!(row, Row(_)) {
                        self.path.push("retrieve");
                    }
                    self.enter(body, &[row])?;
                }
                Ok(Array(i))
            }
            (Some(Source), "each", [], Some(body)) => self.scan(body),
            (Some(Row(row)), op @ ("each" | "each_with_index"), [], Some(body)) => {
                self.project(row, op, body)
            }
            _ => Err(Unknown("unsupported_send_or_arguments")),
        }
    }

    fn scan(&mut self, body: Block) -> Eval {
        if self.active.is_some() {
            return Err(Unknown("nested_source"));
        }
        for row in 1..=self.input.rows {
            self.events.push(json!(["enter", row]));
            self.path.clear();
            self.path.push("acquire");
            self.active = Some(row);
            let result = self.enter(body, &[Row(row)]);
            // Model ensure on fallthrough, next, break and exception alike.
            self.active = None;
            self.path.push("release");
            self.events.push(json!(["release", row]));
            if let Err(Unknown(_)) = result {
                return result;
            }
            if matches!(self.input.fault, "release" | "read_and_release") {
                return Err(Stop::Raise("release_error"));
            }
            match result {
                Ok(_) | Err(Stop::Jump(Exit::Next)) => {}
                Err(Stop::Jump(Exit::Break)) => return Ok(Nil),
                Err(e) => return Err(e),
            }
        }
        Ok(Source)
    }

    fn project(&mut self, row: usize, selector: &str, body: Block) -> Eval {
        self.path.push("read");
        self.events.push(json!([selector, row]));
        if self.active != Some(row) {
            self.late = true;
            if self.profile == Profile::Borrowed {
                return Err(Stop::Raise("expired_row"));
            }
        }
        if matches!(self.input.fault, "read" | "read_and_release") {
            return Err(Stop::Raise("read_error"));
        }
        for col in 0..self.input.width {
            self.events.push(json!(["cell", row, col]));
            let args = [Cell(row, col), Int(col as i64)];
            self.enter(
                body,
                if selector == "each" {
                    &args[..1]
                } else {
                    &args
                },
            )?;
            if self.input.fault == "after_cell" {
                return Err(Stop::Raise("cell_error"));
            }
        }
        Ok(Row(row))
    }
}

pub(super) fn run(
    methods: &[&Method],
    symbol: &str,
    loader: &str,
    input: Input,
    profile: Profile,
) -> Result<Observation, &'static str> {
    let (owner, _) = symbol.split_once('#').ok_or("missing_owner")?;
    let mut vm = Machine {
        methods,
        owner,
        loader,
        input,
        profile,
        frames: vec![],
        heap: vec![],
        reader: None,
        active: None,
        path: vec![],
        events: vec![],
        late: false,
        origin: Value::Null,
        access: Value::Null,
        budget: 4096,
    };
    let result = vm
        .invoke(symbol, &[File, Int(input.start), Separator], None)
        .and_then(|v| vm.snapshot(&v, 0));
    let outcome = match result {
        Ok(value) => json!(["return", value]),
        Err(Stop::Raise(error)) => json!(["raise", error]),
        Err(Unknown(reason)) => return Err(reason),
        Err(Stop::Jump(_)) => return Err("uncaught_jump"),
    };
    Ok(Observation {
        path: vm.path,
        events: vm.events,
        outcome,
        late: vm.late,
        origin: vm.origin,
        access: vm.access,
    })
}
