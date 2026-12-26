//! Canonical features for one discovered group. Local IDs are used only for
//! lookups. Anonymous slots and sends are numbered in first-occurrence order.
use super::super::{
    Discovery, Kind, describe,
    groups::{Graph, Group, Link},
};
use ir_core::{BindingId, Method, Op, Role};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Bag = BTreeMap<String, usize>;
pub(super) type Channels = BTreeMap<&'static str, Bag>;

#[derive(Default)]
struct Builder {
    features: Channels,
    bindings: BTreeMap<usize, usize>,
    selectors: BTreeMap<String, usize>,
    fields: BTreeMap<String, usize>,
}

fn number<K: Ord>(ids: &mut BTreeMap<K, usize>, key: K) -> usize {
    let next = ids.len();
    *ids.entry(key).or_insert(next)
}

pub(super) fn label(kind: Kind) -> String {
    json!(kind).as_str().expect("unit kind").to_string()
}

fn binding_kind(m: &Method, graph: &Graph<'_>, g: &Group, b: usize) -> &'static str {
    if g.states.contains(&b) {
        return "state";
    }
    if graph.is_carried(b) {
        return "carried";
    }
    let slot = &m.arena.bindings[b];
    match slot.role {
        Role::Parameter if slot.owner.0 == 0 => "parameter",
        Role::Parameter | Role::It | Role::Numbered => "item",
        _ => "local",
    }
}

impl Builder {
    fn add(&mut self, channel: &'static str, token: impl Into<String>) {
        *self
            .features
            .entry(channel)
            .or_default()
            .entry(token.into())
            .or_default() += 1;
    }
    fn slot(&mut self, m: &Method, graph: &Graph<'_>, g: &Group, b: BindingId) -> String {
        format!(
            "{}{}",
            binding_kind(m, graph, g, b.0),
            number(&mut self.bindings, b.0)
        )
    }
    fn expression(
        &mut self,
        m: &Method,
        graph: &Graph<'_>,
        g: &Group,
        op: &Op,
        iterator: bool,
    ) -> String {
        match op {
            Op::Read { binding, depth } => {
                format!("read({},{depth})", self.slot(m, graph, g, *binding))
            }
            Op::Write {
                binding,
                operator,
                depth,
                ..
            } => format!(
                "write({},{depth},{operator})",
                self.slot(m, graph, g, *binding)
            ),
            Op::Target { binding, .. } => format!("target({})", self.slot(m, graph, g, *binding)),
            Op::IvarRead { name } => format!("field({})", number(&mut self.fields, name.clone())),
            Op::IvarWrite { name, operator, .. } => format!(
                "field_write({},{operator})",
                number(&mut self.fields, name.clone())
            ),
            Op::Call {
                site,
                receiver,
                args,
                block,
                setter,
            } => {
                let call = &m.sites[*site];
                let selector = if iterator
                    || matches!(
                        call.name.as_str(),
                        "+" | "-"
                            | "*"
                            | "/"
                            | "%"
                            | "**"
                            | "=="
                            | "!="
                            | "<"
                            | ">"
                            | "<="
                            | ">="
                            | "<=>"
                            | "!"
                            | "[]"
                            | "[]="
                            | "<<"
                            | ">>"
                            | "&"
                            | "|"
                            | "^"
                            | "=~"
                            | "!~"
                    ) {
                    call.name.clone()
                } else {
                    format!("send{}", number(&mut self.selectors, call.name.clone()))
                };
                let recv = if receiver.is_none() {
                    "implicit"
                } else if call.receiver.as_deref() == Some("self") {
                    "self"
                } else {
                    "explicit"
                };
                format!(
                    "{selector}({recv},{},{},{},{})",
                    args.len(),
                    block.is_some(),
                    setter,
                    call.safe
                )
            }
            Op::Branch { yes, no, .. } => format!("branch({},{})", yes.len(), no.len()),
            Op::Jump { exit, args } => format!("jump({exit:?},{})", args.len()),
            Op::Literal { form, text }
                if matches!(form.as_str(), "integer_node" | "float_node") =>
            {
                format!("{form}({text})")
            }
            Op::Literal { form, .. } => form.clone(),
            // Constant names and heredoc tags are spelling, like other literals.
            Op::Group { form, token, items } => match token.as_deref() {
                Some(t) if form == "range_node" => format!("{form}({t})"),
                _ => format!("{form}({})", items.len()),
            },
            Op::Block { .. } => "block".into(),
            Op::Yield { args } => format!("yield({})", args.len()),
            Op::And { .. } => "and".into(),
            Op::Or { .. } => "or".into(),
            Op::Opaque { prism_kind, .. } => format!("opaque({prism_kind})"),
        }
    }

    fn edges(&mut self, m: &Method, graph: &Graph<'_>, g: &Group, kinds: &[String]) {
        for (_, e, link) in graph.links(g) {
            let (channel, direction) = match link {
                Link::Internal => ("flow", "internal"),
                Link::In => ("context", "in"),
                Link::Out => ("context", "out"),
            };
            let operand = e
                .binding
                .map(|b| binding_kind(m, graph, g, b))
                .or(e.condition)
                .unwrap_or("-");
            self.add(
                channel,
                format!(
                    "{direction} {} -> {} {} {operand}",
                    kinds[e.from], kinds[e.to], e.kind
                ),
            );
        }
    }

    fn contracts(&mut self, d: &Discovery, entry: &Value) -> BTreeSet<String> {
        let mut laws = BTreeSet::new();
        for evidence in entry["contracts"].as_array().expect("contract evidence") {
            let c = &d.metadata["state_contracts"]
                [evidence["contract"].as_u64().expect("contract id") as usize];
            for role in ["inside", "outside"] {
                for fact in evidence[role].as_array().expect("contract roles") {
                    self.add(
                        "contracts",
                        format!("{role} {}", fact["role"].as_str().expect("role")),
                    );
                }
            }
            for t in c["transitions"].as_array().expect("transitions") {
                self.add(
                    "contracts",
                    format!(
                        "{} {}",
                        t["outcome"].as_str().expect("outcome"),
                        t["transformation"].as_str().expect("transformation")
                    ),
                );
            }
            for law in c["candidates"].as_array().expect("laws") {
                let name = law["law"].as_str().expect("law");
                self.add("contracts", format!("conditional {name}"));
                laws.insert(name.to_owned());
                for id in law["stability_groups"].as_array().expect("read groups") {
                    let group =
                        &d.metadata["stability_groups"][id.as_u64().expect("group") as usize];
                    let status = group["status"].as_str().expect("status");
                    self.add("contracts", format!("stability {name} {status}"));
                }
            }
            for gap in c["gaps"].as_array().expect("contract gaps") {
                self.add("contracts", format!("gap {}", gap.as_str().expect("gap")));
            }
        }
        laws
    }
}

// This stricter comparison keeps endpoints and aliasing of internal edges.
// Unit numbers here are positions within the group only.
type Wire = (usize, usize, String, Option<usize>, String);
pub struct Profile {
    pub(super) wiring: Vec<Wire>,
    pub(super) features: Channels,
    pub(super) units: Vec<(usize, String, Vec<String>)>,
    pub(super) reference: Value,
    pub(super) form: super::super::groups::Form,
    pub(super) id: usize,
}

impl Profile {
    pub(super) fn build(
        m: &Method,
        d: &Discovery,
        graph: &Graph<'_>,
        g: &Group,
        id: usize,
        kinds: &[String],
    ) -> Self {
        let entry = describe(m, d, graph, g);
        let mut b = Builder::default();
        let mut units = vec![];
        let mut lines = BTreeSet::new();
        let mut previous = None;
        let mut external_calls = BTreeSet::new();
        let mut updates = vec![];
        let mut shared_steps = 0usize;
        for contract in entry["contracts"].as_array().expect("contract evidence") {
            let i = contract["contract"].as_u64().expect("contract id") as usize;
            for _ in d.metadata["state_paths"][i]["shared_steps"]
                .as_array()
                .expect("steps")
            {
                b.add("contracts", "shared_decrement_under_same_guard");
                shared_steps += 1;
            }
        }
        for unit in entry["interface"]["external_effects"]
            .as_array()
            .expect("external effects")
        {
            let u = &d.units[unit.as_u64().expect("unit") as usize];
            for root in &u.roots {
                if let Op::Call { site, .. } = m.arena.exprs[root.0].op {
                    external_calls.insert(&m.sites[site].name);
                }
            }
            for o in &u.observations {
                b.add("effects", format!("outside {}", o.kind));
            }
        }
        for (&u, reasons) in &g.members {
            let unit = &d.units[u];
            let kind = &kinds[u];
            b.add("structure", kind);
            if let Some(last) = previous {
                b.add("structure", format!("{last} then {kind}"));
            }
            previous = Some(kind);
            for reason in reasons {
                b.add("structure", format!("{kind} {reason}"));
            }
            lines.extend(unit.lines.iter().copied());
            let mut ops = vec![];
            for e in &unit.expressions {
                if let Op::Write {
                    binding,
                    operator,
                    depth: 1..,
                    ..
                } = &m.arena.exprs[e.0].op
                    && g.states.contains(&binding.0)
                {
                    updates.push(operator);
                }
                let op = b.expression(
                    m,
                    graph,
                    g,
                    &m.arena.exprs[e.0].op,
                    unit.kind == Kind::Iteration && unit.roots.contains(e),
                );
                b.add("expressions", format!("{kind} {op}"));
                ops.push(op);
            }
            for pair in ops.windows(2) {
                b.add("expressions", format!("{} then {}", pair[0], pair[1]));
            }
            for o in &unit.observations {
                b.add("effects", format!("{kind} {}", o.kind));
            }
            units.push((u, kind.clone(), ops));
        }
        b.edges(m, graph, g, kinds);
        let laws = b.contracts(d, &entry);
        for side in ["inputs", "outputs"] {
            for slot in entry["interface"][side].as_array().expect("interface") {
                let role = binding_kind(m, graph, g, slot.as_u64().expect("binding") as usize);
                b.add("context", format!("{side} {role}"));
            }
        }
        if !g.states.is_empty() {
            b.add(
                "contracts",
                format!(
                    "state {}",
                    entry["state_boundary"]["usage"].as_str().expect("usage")
                ),
            );
            for slot in &g.states {
                b.add(
                    "contracts",
                    format!("origin {:?}", m.arena.bindings[*slot].role),
                );
            }
        }
        let positions: BTreeMap<_, _> =
            g.members.keys().enumerate().map(|(i, &u)| (u, i)).collect();
        let mut wiring = vec![];
        for (_, edge, _) in graph.links(g) {
            if let (Some(&from), Some(&to)) = (positions.get(&edge.from), positions.get(&edge.to)) {
                let slot = edge.binding.map(|x| number(&mut b.bindings, x));
                wiring.push((
                    from,
                    to,
                    edge.kind.to_owned(),
                    slot,
                    edge.condition.unwrap_or("").to_owned(),
                ));
            }
        }
        wiring.sort();
        let mut names: Vec<_> = b.selectors.into_iter().collect();
        names.sort_by_key(|(_, index)| *index);
        let reference = json!({"candidate":id,"kind":g.form,"members":entry["members"],"lines":lines,
            "states":g.states,"state_updates":updates,"shared_steps":shared_steps,"state_usage":entry["state_boundary"]["usage"],"conditional_laws":laws,
            "selectors":names.iter().map(|(name,_)|name).collect::<Vec<_>>(),"external_calls":external_calls,
            "review":entry["review"]});
        Self {
            features: b.features,
            wiring,
            units,
            reference,
            form: g.form,
            id,
        }
    }
}
