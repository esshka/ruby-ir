//! Seed and close groups on observed def-use, state and control relations.
//! This pass deliberately has no access to the allocation simulator.
use super::{Discovery, Kind};
use ir_core::{Method, Op};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) type Ids = BTreeSet<usize>;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Form {
    Calculation,
    State,
    Process,
}

#[derive(Clone)]
pub(super) struct Group {
    pub form: Form,
    pub states: Ids,
    pub contracts: Ids,
    pub members: BTreeMap<usize, BTreeSet<&'static str>>,
    pub boundary: Option<usize>,
}
impl Group {
    fn new(form: Form, states: Ids) -> Self {
        Self {
            form,
            states,
            contracts: Ids::new(),
            members: BTreeMap::new(),
            boundary: None,
        }
    }
    fn mark(&mut self, u: usize, reason: &'static str) {
        self.members.entry(u).or_default().insert(reason);
    }
    pub fn has(&self, u: usize) -> bool {
        self.members.contains_key(&u)
    }
}

pub(super) struct Edge<'a> {
    pub from: usize,
    pub to: usize,
    pub binding: Option<usize>,
    pub kind: &'a str,
    pub condition: Option<&'a str>,
}
/// The position of an edge relative to one group.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Link {
    Internal,
    In,
    Out,
}
pub(super) struct Graph<'a> {
    d: &'a Discovery,
    edges: Vec<Edge<'a>>,
    writes: Vec<Ids>,
    slots: BTreeMap<usize, Ids>,
    users: Vec<Ids>,
    incoming: Vec<Vec<usize>>,
    local: Ids,
}

impl<'a> Graph<'a> {
    pub fn new(m: &Method, d: &'a Discovery) -> Self {
        let mut slots = BTreeMap::<_, Ids>::new();
        for (id, contract) in d.metadata["state_contracts"]
            .as_array()
            .expect("contracts")
            .iter()
            .enumerate()
        {
            let b = contract["binding"].as_u64().expect("state binding") as usize;
            slots.entry(b).or_default().insert(id);
        }
        let mut local = Ids::new();
        let mut writes = vec![];
        for u in &d.units {
            if matches!(
                u.kind,
                Kind::LocalValue | Kind::ConditionalWrite | Kind::ValueChoice
            ) && !u.has_barrier(m)
            {
                local.insert(u.id);
            }
            writes.push(
                u.expressions
                    .iter()
                    .filter_map(|e| match m.arena.exprs[e.0].op {
                        Op::Write { binding, .. } | Op::Target { binding, .. }
                            if slots.contains_key(&binding.0) =>
                        {
                            Some(binding.0)
                        }
                        _ => None,
                    })
                    .collect(),
            );
        }
        let mut users = vec![Ids::new(); d.units.len()];
        let mut incoming = vec![vec![]; d.units.len()];
        let mut edges = vec![];
        for (i, raw) in d.edges.iter().enumerate() {
            let from = raw["from"].as_u64().expect("edge source") as usize;
            let to = raw["to"].as_u64().expect("edge destination") as usize;
            let kind = raw["kind"].as_str().expect("edge kind");
            if matches!(kind, "data" | "loop_carried") {
                users[from].insert(to);
            }
            incoming[to].push(i);
            edges.push(Edge {
                from,
                to,
                kind,
                binding: raw["binding"].as_u64().map(|x| x as usize),
                condition: raw["condition"].as_str(),
            });
        }
        Self {
            d,
            edges,
            writes,
            slots,
            users,
            incoming,
            local,
        }
    }

    /// Edges that touch the group, with their index in the discovery graph.
    pub fn links(&self, g: &Group) -> impl Iterator<Item = (usize, &Edge<'a>, Link)> {
        self.edges.iter().enumerate().filter_map(|(i, e)| {
            let link = match (g.has(e.from), g.has(e.to)) {
                (true, true) => Link::Internal,
                (false, true) => Link::In,
                (true, false) => Link::Out,
                (false, false) => return None,
            };
            Some((i, e, link))
        })
    }
    pub fn is_carried(&self, binding: usize) -> bool {
        self.slots.contains_key(&binding)
    }
    pub fn writes(&self, unit: usize, binding: usize) -> bool {
        self.writes[unit].contains(&binding)
    }
    pub fn writes_state_of(&self, unit: usize, g: &Group) -> bool {
        !self.writes[unit].is_disjoint(&g.states)
    }
    pub fn writes_other_state(&self, unit: usize, g: &Group) -> bool {
        !self.writes[unit].is_subset(&g.states)
    }

    // Keep individual hypotheses as well as connected components. Sharing
    // an iterator or a generic sink is not evidence of coupled state.
    fn state_sets(&self) -> Vec<Ids> {
        let mut adjacent = BTreeMap::<usize, Ids>::new();
        let mut sets: Vec<_> = self.slots.keys().map(|&b| Ids::from([b])).collect();
        for u in &self.d.units {
            if u.reachability != "reachable" {
                continue;
            }
            for &writer in &self.writes[u.id] {
                for &input in &u.inputs {
                    if input != writer && self.slots.contains_key(&input) {
                        adjacent.entry(writer).or_default().insert(input);
                        adjacent.entry(input).or_default().insert(writer);
                    }
                }
            }
        }
        let mut visited = Ids::new();
        for &b in adjacent.keys() {
            if visited.contains(&b) {
                continue;
            }
            let mut stack = vec![b];
            let mut component = Ids::new();
            while let Some(next) = stack.pop() {
                if visited.insert(next) {
                    component.insert(next);
                    stack.extend(&adjacent[&next]);
                }
            }
            sets.push(component);
        }
        sets
    }

    // A producer becomes private once every distinct reader has joined.
    // Count readers rather than edges (both arms of a Phi can reach a read).
    fn absorb_private(&self, g: &mut Group) {
        let mut pending: VecDeque<_> = g.members.keys().copied().collect();
        let mut reached = BTreeMap::<usize, Ids>::new();
        while let Some(to) = pending.pop_front() {
            for &i in &self.incoming[to] {
                let e = &self.edges[i];
                let from = e.from;
                if e.kind != "data"
                    || g.has(from)
                    || !self.local.contains(&from)
                    || !self.writes[from].is_empty()
                    || self.d.units[from].scope != self.d.units[to].scope
                {
                    continue;
                }
                let readers = reached.entry(from).or_default();
                readers.insert(to);
                if readers.len() == self.users[from].len() {
                    g.mark(from, "private_input");
                    pending.push_back(from);
                }
            }
        }
    }

    fn state_group(&self, states: Ids) -> Group {
        let mut group = Group::new(Form::State, states);
        for b in &group.states {
            group.contracts.extend(&self.slots[b]);
        }
        for u in &self.d.units {
            if u.reachability != "reachable" {
                continue;
            }
            let local = self.local.contains(&u.id);
            if !self.writes[u.id].is_disjoint(&group.states)
                && matches!(
                    u.kind,
                    Kind::CapturedUpdate
                        | Kind::StateSeed
                        | Kind::LocalValue
                        | Kind::ConditionalWrite
                        | Kind::ValueChoice
                )
            {
                group.mark(u.id, "state_write");
            }
            if !u.inputs.is_disjoint(&group.states)
                && (local || matches!(u.kind, Kind::SkipGuard | Kind::StopGuard) || group.has(u.id))
            {
                group.mark(u.id, "state_read");
            }
            for r in &u.contract_roles {
                if !group.contracts.contains(&r.contract) {
                    continue;
                }
                match r.role {
                    "initial" | "update" if group.has(u.id) => group.mark(u.id, r.role),
                    "decrement_source" if local => group.mark(u.id, r.role),
                    _ => {}
                }
            }
        }
        self.absorb_private(&mut group);
        group
    }

    fn expand(&self, base: &Group) -> Option<Group> {
        let mut g = base.clone();
        g.form = Form::Process;
        let mut pending: VecDeque<_> = g.members.keys().copied().collect();
        while let Some(to) = pending.pop_front() {
            for &i in &self.incoming[to] {
                let e = &self.edges[i];
                let source = &self.d.units[e.from];
                let reason = match (e.kind, source.kind) {
                    ("activation", Kind::Iteration) => "activates_member",
                    ("control", Kind::SkipGuard | Kind::StopGuard) => "controls_member",
                    _ => continue,
                };
                if !g.has(e.from) {
                    pending.push_back(e.from);
                }
                g.mark(e.from, reason);
                if source
                    .contract_roles
                    .iter()
                    .any(|r| r.role == "bound_witness" && g.contracts.contains(&r.contract))
                {
                    g.mark(e.from, "bound_witness");
                }
            }
        }
        if g.members.len() == base.members.len()
            || !g
                .members
                .keys()
                .any(|&id| self.d.units[id].kind == Kind::Iteration)
        {
            return None;
        }
        self.absorb_private(&mut g);
        Some(g)
    }

    pub fn candidates(&self) -> Result<Vec<Group>, &'static str> {
        if self.slots.len() > 64 || self.d.boundaries.len() > 128 {
            return Err("group_budget");
        }
        let sets = self.state_sets();
        let bound = self.d.boundaries.len() + sets.len() * 2;
        if bound > 128 || bound.saturating_mul(self.edges.len() + self.d.units.len()) > 2_000_000 {
            return Err("group_budget");
        }
        let mut groups = vec![];
        for (id, b) in self.d.boundaries.iter().enumerate() {
            if !self.writes[b.unit].is_empty() {
                continue;
            }
            let mut g = Group::new(Form::Calculation, Ids::new());
            g.boundary = Some(id);
            g.mark(b.unit, "shared_result");
            self.absorb_private(&mut g);
            groups.push(g);
        }
        for states in sets {
            let base = self.state_group(states);
            if !base.members.keys().any(|&u| {
                !self.writes[u].is_disjoint(&base.states)
                    && self.d.units[u].kind == Kind::CapturedUpdate
            }) {
                continue;
            }
            let process = self.expand(&base);
            if base.members.len() > 1 {
                groups.push(base);
            }
            if let Some(process) = process {
                groups.push(process);
            }
        }
        Ok(groups)
    }
}
