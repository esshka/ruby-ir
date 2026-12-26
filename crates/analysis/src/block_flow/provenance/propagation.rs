use super::*;
use ir_core::{Op, Role};

impl<'a> Engine<'a> {
    pub(super) fn push(&mut self, expr: Option<ExprId>, term: Term<'a>) -> Result<ValueId> {
        if self.values.len() >= 32768 {
            return Err(Limitation {
                reason: "value_budget",
                expr,
            });
        }
        let id = ValueId(self.values.len());
        self.values.push(Value {
            expr,
            iteration: self.iteration,
            term,
        });
        Ok(id)
    }
    pub(super) fn all(&mut self, left: ValueId, right: ValueId) -> Result<ValueId> {
        if left == ValueId(0) {
            return Ok(right);
        }
        self.push(None, Term::All { left, right })
    }
    fn join(&mut self, mut states: Vec<State>) -> Result<State> {
        if states.len() == 1 {
            return Ok(states.pop().unwrap());
        }
        let guard = self.push(
            None,
            Term::Any {
                guards: states.iter().map(|s| s.guard).collect(),
            },
        )?;
        let mut env = BTreeMap::new();
        for (&b, &v) in &states[0].env {
            if !states.iter().all(|s| s.env.contains_key(&b)) {
                continue;
            }
            let merged = if states.iter().all(|s| s.env[&b] == v) {
                v
            } else {
                let arms = states
                    .iter()
                    .map(|s| Arm {
                        guard: s.guard,
                        value: s.env[&b],
                    })
                    .collect();
                self.push(None, Term::Phi { arms })?
            };
            env.insert(b, merged);
        }
        Ok(State { guard, env })
    }

    // Pure syntax without a CFG event is materialized on demand. Calls and
    // reads must already have executed, so no expression is evaluated twice.
    pub(super) fn value(&mut self, id: ExprId) -> Result<ValueId> {
        if let Some(v) = self.results[id.0] {
            return Ok(v);
        }
        let term = match &self.m.arena.exprs[id.0].op {
            Op::Literal { form, text } => Term::Literal { form, text },
            Op::IvarRead { name } => Term::Field { name },
            // The field is a fresh observation. Do not propagate writes between
            // occurrences without alias and call-effect information.
            Op::IvarWrite {
                name,
                operator,
                value,
            } => {
                let rhs = self.value(*value)?;
                if operator == "=" {
                    return Ok(rhs);
                }
                let old = self.field_before(id, name)?;
                if operator == "||=" {
                    return self.choice(id, old, old, rhs);
                }
                if operator == "&&=" {
                    return self.choice(id, old, rhs, old);
                }
                Term::Operator {
                    name: operator.trim_end_matches('='),
                    left: old,
                    right: rhs,
                }
            }
            Op::Group { form, token, items } => {
                if matches!(
                    form.as_str(),
                    "statements_node" | "parentheses_node" | "implicit_node"
                ) {
                    return self.last(items);
                }
                Term::Group {
                    form,
                    token: token.as_deref(),
                    items: items
                        .iter()
                        .map(|&i| self.value(i))
                        .collect::<Result<_>>()?,
                }
            }
            Op::Branch { predicate, yes, no } => {
                let test = self.value(*predicate)?;
                let t = self.last(yes)?;
                let f = self.last(no)?;
                return self.choice(id, test, t, f);
            }
            Op::And { left, right } | Op::Or { left, right } => {
                let l = self.value(*left)?;
                let r = self.value(*right)?;
                return if matches!(self.m.arena.exprs[id.0].op, Op::And { .. }) {
                    self.choice(id, l, r, l)
                } else {
                    self.choice(id, l, l, r)
                };
            }
            _ => {
                return Err(Limitation {
                    reason: "unavailable_expression_value",
                    expr: Some(id),
                });
            }
        };
        let v = self.push(Some(id), term)?;
        self.results[id.0] = Some(v);
        Ok(v)
    }
    fn field_before(&mut self, id: ExprId, name: &'a str) -> Result<ValueId> {
        if let Some(v) = self.old[id.0] {
            return Ok(v);
        }
        let v = self.push(Some(id), Term::Field { name })?;
        self.old[id.0] = Some(v);
        Ok(v)
    }

    fn last(&mut self, body: &[ExprId]) -> Result<ValueId> {
        match body.last() {
            Some(&id) => self.value(id),
            None => self.push(None, Term::Nil),
        }
    }
    fn choice(&mut self, id: ExprId, test: ValueId, t: ValueId, f: ValueId) -> Result<ValueId> {
        let yes = self.push(
            None,
            Term::Test {
                value: test,
                truthy: true,
            },
        )?;
        let no = self.push(
            None,
            Term::Test {
                value: test,
                truthy: false,
            },
        )?;
        let v = self.push(
            Some(id),
            Term::Phi {
                arms: vec![
                    Arm {
                        guard: yes,
                        value: t,
                    },
                    Arm {
                        guard: no,
                        value: f,
                    },
                ],
            },
        )?;
        self.results[id.0] = Some(v);
        Ok(v)
    }

    fn event(&mut self, n: &cfg::Node<'_>, state: &mut State) -> Result<()> {
        let id = n.expr.expect("expression event");
        let (kind, binding, value) = match n.action {
            Action::Read { binding } => {
                let v = state.env[&binding.0];
                self.old[id.0] = Some(v);
                self.results[id.0] = Some(v);
                ("read", Some(binding), v)
            }
            Action::Write {
                binding,
                operator,
                value,
            } => {
                let rhs = self.value(value)?;
                let input = match operator {
                    "=" | "||=" | "&&=" => rhs,
                    _ => {
                        let left = self.old[id.0].expect("compound read");
                        // Borrow the operator spelling from the arena, not the graph.
                        let Op::Write { operator, .. } = &self.m.arena.exprs[id.0].op else {
                            unreachable!()
                        };
                        self.push(
                            Some(id),
                            Term::Operator {
                                name: operator.trim_end_matches('='),
                                left,
                                right: rhs,
                            },
                        )?
                    }
                };
                let v = self.push(Some(id), Term::Assignment { binding, input })?;
                self.results[id.0] = Some(v);
                if matches!(operator, "||=" | "&&=") {
                    let old = self.old[id.0].expect("conditional read");
                    if operator == "||=" {
                        self.choice(id, old, old, v)?;
                    } else {
                        self.choice(id, old, v, old)?;
                    }
                }
                state.env.insert(binding.0, v);
                ("write", Some(binding), v)
            }
            Action::Next | Action::Break | Action::Return => {
                let Op::Jump { args, .. } = &self.m.arena.exprs[id.0].op else {
                    unreachable!()
                };
                let v = match args.as_slice() {
                    [] => self.push(Some(id), Term::Nil)?,
                    [arg] => self.value(*arg)?,
                    _ => {
                        let items = args.iter().map(|&a| self.value(a)).collect::<Result<_>>()?;
                        self.push(
                            Some(id),
                            Term::Group {
                                form: "jump_arguments",
                                token: None,
                                items,
                            },
                        )?
                    }
                };
                let kind = match n.action {
                    Action::Next => "next",
                    Action::Break => "break",
                    _ => "return",
                };
                (kind, None, v)
            }
            Action::Call { .. } => {
                let Op::Call {
                    site,
                    receiver,
                    args,
                    block,
                    setter,
                } = &self.m.arena.exprs[id.0].op
                else {
                    unreachable!()
                };
                let site = &self.m.sites[*site];
                let receiver = receiver.map(|r| self.value(r)).transpose()?;
                let args = args
                    .iter()
                    .map(|&i| self.value(i))
                    .collect::<Result<Vec<_>>>()?;
                let v = self.push(
                    Some(id),
                    Term::Call {
                        name: &site.name,
                        receiver,
                        args,
                        safe: site.safe,
                        block: *block,
                        setter: *setter,
                    },
                )?;
                let result = if let Some(receiver) = receiver.filter(|_| site.safe) {
                    let nil = self.push(None, Term::Nil)?;
                    let skip = self.push(
                        None,
                        Term::IsNil {
                            value: receiver,
                            expected: true,
                        },
                    )?;
                    let run = self.push(
                        None,
                        Term::IsNil {
                            value: receiver,
                            expected: false,
                        },
                    )?;
                    self.push(
                        Some(id),
                        Term::Phi {
                            arms: vec![
                                Arm {
                                    guard: skip,
                                    value: nil,
                                },
                                Arm {
                                    guard: run,
                                    value: v,
                                },
                            ],
                        },
                    )?
                } else {
                    v
                };
                self.results[id.0] = Some(result);
                ("call", None, v)
            }
            _ => unreachable!(),
        };
        self.events.push(Event {
            node: n.id,
            expr: id,
            scope: n.scope,
            line: n.line,
            iteration: self.iteration,
            guard: state.guard,
            kind,
            binding,
            value,
        });
        Ok(())
    }

    fn enter(&mut self, state: &mut State, scope: ScopeId, iterator: Option<ExprId>) -> Result<()> {
        for &binding in &self.m.arena.scopes[scope.0].bindings {
            let term = match (self.m.arena.bindings[binding.0].role, iterator) {
                (Role::Local | Role::BlockLocal, _) => Term::Nil,
                (_, None) => Term::Parameter { binding },
                (_, Some(iterator)) => Term::Item {
                    binding,
                    scope,
                    iterator,
                },
            };
            state.env.insert(binding.0, self.push(None, term)?);
        }
        Ok(())
    }

    // The internal test of @x ||= y observes @x. A second test on the
    // whole expression (if @x ||= y) observes the guarded result instead.
    fn predicate(&mut self, id: ExprId) -> Result<ValueId> {
        if let Op::IvarWrite { name, operator, .. } = &self.m.arena.exprs[id.0].op
            && matches!(operator.as_str(), "||=" | "&&=")
            && self.old[id.0].is_none()
        {
            return self.field_before(id, name);
        }
        self.value(id)
    }

    fn guard(
        &mut self,
        g: &Graph<'_>,
        edge: Edge,
        guard: ValueId,
        predicate: Option<ValueId>,
    ) -> Result<ValueId> {
        let n = &g.nodes[edge.from];
        let test = match edge.kind {
            Route::Truthy | Route::Falsy => Term::Test {
                value: predicate.expect("test node"),
                truthy: edge.kind == Route::Truthy,
            },
            Route::Nil | Route::NonNil => {
                let Op::Call {
                    receiver: Some(r), ..
                } = self.m.arena.exprs[n.expr.unwrap().0].op
                else {
                    unreachable!()
                };
                Term::IsNil {
                    value: self.value(r)?,
                    expected: edge.kind == Route::Nil,
                }
            }
            Route::First | Route::Empty => {
                let site = g.loops.iter().find(|l| l.call == n.id).unwrap();
                Term::HasItem {
                    scope: site.scope,
                    stage: "first",
                    expected: edge.kind == Route::First,
                }
            }
            Route::Exhausted => Term::HasItem {
                scope: n.scope,
                stage: "more",
                expected: false,
            },
            _ => return Ok(guard),
        };
        let v = self.push(n.expr, test)?;
        self.all(guard, v)
    }

    pub(super) fn propagate(
        &mut self,
        g: &Graph<'_>,
        schedule: &Schedule,
        loops: &mut [LoopState],
        seed: Option<(Point, State)>,
    ) -> Result<()> {
        let (start, input) = seed.unwrap_or_else(|| {
            (
                g.entry,
                State {
                    guard: ValueId(0),
                    env: BTreeMap::new(),
                },
            )
        });
        let preview = self.iteration.is_some();
        let scope = g.nodes[start].scope;
        self.work += schedule.order.len() + self.results.len();
        if self.work > 500_000 {
            return Err(Limitation {
                reason: "propagation_budget",
                expr: None,
            });
        }
        self.results.fill(None);
        self.old.fill(None);
        let mut incoming = vec![vec![]; g.nodes.len()];
        incoming[start].push(input);
        for &p in &schedule.order {
            if incoming[p].is_empty() {
                continue;
            }
            let n = &g.nodes[p];
            let mut state = self.join(std::mem::take(&mut incoming[p]))?;
            let local = &mut loops[n.scope.0];
            match n.action {
                Action::Entry => self.enter(&mut state, n.scope, None)?,
                Action::Next
                | Action::Break
                | Action::Return
                | Action::Read { .. }
                | Action::Write { .. }
                | Action::Call { .. } => {
                    self.event(n, &mut state)?;
                    if let Some(l) = g.loops.iter().find(|l| l.call == p) {
                        loops[l.scope.0].initial = Some(state.clone());
                    }
                }
                Action::BlockEntry => {
                    let l = g.loops.iter().find(|l| l.entry == p).unwrap();
                    let call = g.nodes[l.call].expr.unwrap();
                    if !preview {
                        for &b in &local.bindings {
                            let v = self.push(
                                None,
                                Term::Current {
                                    scope: n.scope,
                                    binding: b,
                                },
                            )?;
                            state.env.insert(b.0, v);
                        }
                    }
                    self.enter(&mut state, n.scope, Some(call))?;
                    if !preview {
                        local.current = Some(state.clone())
                    }
                }
                Action::Latch => local.latch = Some(state.clone()),
                Action::Resume => {
                    let l = g.loops.iter().find(|l| l.resume == p).unwrap();
                    loops[l.scope.0].after = Some(state.clone());
                }
                _ => {}
            }
            let predicate = if matches!(n.action, Action::Test) {
                Some(self.predicate(n.expr.unwrap())?)
            } else {
                None
            };
            for &e in &schedule.outgoing[p] {
                self.work += 1 + state.env.len();
                if self.work > 500_000 {
                    return Err(Limitation {
                        reason: "propagation_budget",
                        expr: n.expr,
                    });
                }
                let guard = self.guard(g, e, state.guard, predicate)?;
                let outcome = match e.kind {
                    Route::Next => Some("next"),
                    Route::Break => Some("break"),
                    Route::Return => Some("return"),
                    _ if matches!(g.nodes[e.to].action, Action::Latch) => Some("normal"),
                    _ => None,
                };
                if let Some(kind) = outcome
                    && n.scope != ScopeId(0)
                {
                    let l = &mut loops[n.scope.0];
                    l.outcomes.push(Outcome {
                        node: p,
                        kind,
                        guard,
                        values: state.select(&l.bindings),
                    });
                }
                if !preview || g.nodes[e.to].scope == scope {
                    incoming[e.to].push(State {
                        guard,
                        env: state.env.clone(),
                    });
                }
            }
        }
        Ok(())
    }
}
