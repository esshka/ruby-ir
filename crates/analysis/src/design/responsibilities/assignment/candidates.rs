//! Naming evidence only. No Rails constant resolution or runtime type claims.
use super::{Discovery, Host, Mode};
use crate::design::architecture;
use ir_core::{Method, Op};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub struct Inventory {
    counts: BTreeMap<String, usize>,
    owners: BTreeSet<String>,
    selectors: BTreeMap<String, BTreeSet<String>>,
}

impl Inventory {
    pub(in crate::design::responsibilities) fn has_owner(&self, name: &str) -> bool {
        self.owners.contains(name)
    }
    pub fn new(counts: BTreeMap<String, usize>) -> Self {
        let mut owners = BTreeSet::new();
        let mut selectors = BTreeMap::<_, BTreeSet<_>>::new();
        for symbol in counts.keys() {
            if let Some((owner, selector)) = symbol.rsplit_once('#') {
                owners.insert(owner.to_owned());
                selectors
                    .entry(selector.to_owned())
                    .or_default()
                    .insert(owner.to_owned());
            } else if let Some((owner, _)) = symbol.rsplit_once('.') {
                owners.insert(owner.to_owned());
            }
        }
        Self {
            counts,
            owners,
            selectors,
        }
    }
}

fn words(name: &str) -> String {
    name.split('_')
        .filter_map(|part| {
            let mut chars = part.chars();
            Some(format!(
                "{}{}",
                chars.next()?.to_ascii_uppercase(),
                chars.as_str()
            ))
        })
        .collect()
}

pub(super) fn direct_send(m: &Method, e: usize) -> Option<(usize, &str)> {
    let Op::Call {
        site,
        receiver: Some(r),
        ..
    } = m.arena.exprs[e].op
    else {
        return None;
    };
    let Op::Read { binding, .. } = m.arena.exprs[r.0].op else {
        return None;
    };
    let name = &m.sites[site].name;
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        .then_some((binding.0, name))
}

// Each binding is its own hypothesis, even when the parameter is shadowed.
fn receivers(m: &Method, d: &Discovery, index: &Inventory) -> Vec<Host> {
    let mut reads = BTreeMap::<usize, BTreeMap<&str, Vec<usize>>>::new();
    for u in &d.units {
        if u.reachability != "reachable" {
            continue;
        }
        for e in &u.expressions {
            if let Some((b, name)) = direct_send(m, e.0) {
                reads
                    .entry(b)
                    .or_default()
                    .entry(name)
                    .or_default()
                    .push(e.0);
            }
        }
    }
    let mut hosts = vec![];
    for (binding, sites) in reads {
        let spelling = &m.arena.bindings[binding].name;
        let expected = words(spelling);
        let mut candidates = BTreeSet::new();
        let mut unnamed = BTreeSet::new();
        for selector in sites.keys() {
            if let Some(owners) = index.selectors.get(*selector) {
                for owner in owners {
                    if owner.rsplit("::").next() == Some(expected.as_str()) {
                        candidates.insert(owner);
                    } else if owners.len() == 1 {
                        unnamed.insert(owner);
                    }
                }
            }
        }
        let named = !candidates.is_empty();
        if !named {
            candidates = unnamed;
        }
        let ambiguous = candidates.len() > 1;
        for owner in candidates {
            let mut evidence = vec![];
            let mut supported = BTreeSet::new();
            let mut blockers = BTreeSet::new();
            if ambiguous {
                blockers.insert("ambiguous_receiver");
            }
            for (selector, exprs) in &sites {
                let symbol = format!("{owner}#{selector}");
                if let Some(&count) = index.counts.get(&symbol) {
                    if count > 1 {
                        blockers.insert("ambiguous_definition");
                    }
                    supported.extend(exprs);
                    let owners = &index.selectors[*selector];
                    evidence.push(json!({"symbol":symbol,"definitions":count,"expressions":exprs,
                        "selector_owner_count":owners.len(),"selector_owners":owners.iter().take(8).collect::<Vec<_>>()}));
                }
            }
            hosts.push(Host{id:format!("receiver:{binding}:{owner}"),owner:Some(owner.clone()),
                mode:Mode::Receiver,binding:Some(binding),units:BTreeSet::new(),supported,blockers,
                evidence:json!({"basis":if named{"binding_name_and_selector"}else{"unique_selector"},
                    "name":spelling,"matches":evidence})});
        }
    }
    hosts
}

fn collections(m: &Method, d: &Discovery, index: &Inventory) -> Vec<Host> {
    // Restrict association evidence to actual argument reads. An unrelated
    // read in the same unit (e.g. a sibling argument) does not qualify.
    let mut inputs = BTreeMap::<usize, BTreeSet<usize>>::new();
    for e in &d.edges {
        if e["kind"] == "data"
            && let (Some(read), Some(from)) = (e["read"].as_u64(), e["from"].as_u64())
        {
            inputs
                .entry(read as usize)
                .or_default()
                .insert(from as usize);
        }
    }
    let mut groups = BTreeMap::<String, (BTreeSet<usize>, Vec<serde_json::Value>)>::new();
    for u in &d.units {
        if u.reachability != "reachable" {
            continue;
        }
        for e in &u.expressions {
            let Op::Call {
                site,
                receiver: Some(r),
                args: ref arguments,
                ..
            } = m.arena.exprs[e.0].op
            else {
                continue;
            };
            let verb = &m.sites[site].name;
            if !matches!(verb.as_str(), "build" | "create" | "create!") {
                continue;
            }
            let Op::Call {
                site: source,
                args,
                block: None,
                ..
            } = &m.arena.exprs[r.0].op
            else {
                continue;
            };
            let collection = &m.sites[*source].name;
            let Some(base) = collection.strip_suffix('s') else {
                continue;
            };
            let owner = words(base);
            if !args.is_empty() || !index.owners.contains(&owner) {
                continue;
            }
            let (units, calls) = groups.entry(owner).or_default();
            units.insert(u.id);
            let mut pending = arguments.clone();
            let mut producers = BTreeSet::new();
            while let Some(arg) = pending.pop() {
                match &m.arena.exprs[arg.0].op {
                    Op::Group { items, .. } => pending.extend(items),
                    Op::Read { .. } => {
                        if let Some(sources) = inputs.get(&arg.0) {
                            producers.extend(sources.iter().copied());
                        }
                    }
                    _ => {}
                }
            }
            units.extend(&producers);
            calls.push(json!({"unit":u.id,"expr":e,"collection":collection,"selector":verb,"producers":producers}));
        }
    }
    groups
        .into_iter()
        .map(|(owner, (units, calls))| Host {
            id: format!("collection:{owner}"),
            owner: Some(owner),
            mode: Mode::CollectionClass,
            binding: None,
            units,
            supported: BTreeSet::new(),
            blockers: BTreeSet::new(),
            evidence: json!({"basis":"collection_name_convention","calls":calls}),
        })
        .collect()
}

pub(super) fn generate(m: &Method, d: &Discovery, index: &Inventory) -> Vec<Host> {
    let owner = m
        .symbol
        .0
        .rsplit_once(['#', '.'])
        .map(|(owner, _)| owner.to_string());
    let mut hosts = vec![Host {
        id: "keep".into(),
        owner,
        mode: Mode::Keep,
        binding: None,
        units: BTreeSet::new(),
        supported: BTreeSet::new(),
        blockers: BTreeSet::new(),
        evidence: json!({"basis":"lexical_owner","symbol":m.symbol}),
    }];
    hosts.extend(receivers(m, d, index));
    hosts.extend(collections(m, d, index));
    if d.boundaries.is_empty() {
        return hosts;
    }
    let regions = architecture::regions(m).unwrap_or_default();
    for (id, b) in d.boundaries.iter().enumerate() {
        let unit = b.unit;
        let helper = regions
            .iter()
            .find(|r| b.roots == [r.root] && b.output == r.output.0 && b.value == r.merged.0)
            .and_then(|r| architecture::helper_name(m, None, r).ok());
        let owner = helper.as_ref().map(|(name, _)| name.clone());
        let mut blockers = BTreeSet::new();
        if owner.as_ref().is_some_and(|o| index.owners.contains(o)) {
            blockers.insert("indexed_owner_collision");
        }
        hosts.push(Host {
            id: format!("new:{id}"),
            owner,
            mode: Mode::NewClass,
            binding: None,
            units: BTreeSet::from([unit]),
            supported: BTreeSet::new(),
            blockers,
            evidence: json!({"basis":"shared_boundary","boundary":id,
                "helper":helper.map(|(c,f)|format!("{c}.{f}"))}),
        });
    }
    hosts
}
