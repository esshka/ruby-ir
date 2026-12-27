//! What a change touches: definitions, their possible callers, and writes that
//! skip the callbacks that the change adds.
use super::{envelope, index, revision};
use anyhow::{Result, anyhow};
use ir_analysis::bulk_write::{self, bulk_writes};
use ir_core::{Located, Mention, MentionKind, Method};
use ir_store::{Database, Usage, View};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Longest list per method, class or section. The rest is only counted.
const LIMIT: usize = 20;

pub fn review(root: &Path, db: &Path, base: &str, head: Option<&str>) -> Result<Value> {
    let root = root.canonicalize()?;
    let head = head.map(|h| revision::commit(&root, h)).transpose()?;
    let start = revision::commit(&root, base)?;
    let start = revision::common_ancestor(&root, &start, head.as_deref().unwrap_or("HEAD"))?;
    let scratch = tempfile::tempdir()?;
    let export = |commit: &str, name: &str| -> Result<Database> {
        let source = revision::export(&root, commit)?;
        let db = scratch.path().join(name);
        index(source.path(), &db)?;
        Database::open(&db, false)
    };
    let (old, new) = std::thread::scope(|threads| {
        let old = threads.spawn(|| export(&start, "base"));
        let new = match &head {
            Some(commit) => export(commit, "head"),
            None => index(&root, db).and_then(|_| Database::open(db, false)),
        };
        (old.join(), new)
    });
    let mut old = old.map_err(|_| anyhow!("the index of the base stopped"))??;
    let mut new = new?;
    let (before, after) = (old.view()?, new.view()?);
    let mut data = report(&before, &after)?;
    data["base"] = json!({"revision":base,"commit":start,"snapshot":before.snapshot});
    data["head"] = json!({"commit":head,"snapshot":after.snapshot});
    Ok(envelope(&after.snapshot, data))
}

struct Change {
    symbol: String,
    before: Option<Located>,
    after: Option<Located>,
}
impl Change {
    fn current(&self) -> &Located {
        self.after.as_ref().or(self.before.as_ref()).unwrap()
    }
    fn kind(&self) -> &'static str {
        kind(self.before.is_some(), self.after.is_some())
    }
}
fn kind(before: bool, after: bool) -> &'static str {
    match (before, after) {
        (false, _) => "added",
        (_, false) => "removed",
        _ => "changed",
    }
}

type Definitions = BTreeMap<String, [Vec<Located>; 2]>;

/// A definition that only moved, also to another file, is not a change.
fn changes(definitions: Definitions) -> Vec<Change> {
    let mut result = vec![];
    for (symbol, [mut before, mut after]) in definitions {
        before.retain(|old| {
            let same = after
                .iter()
                .position(|new| new.method.digest == old.method.digest);
            same.map(|i| after.remove(i)).is_none()
        });
        let (mut before, mut after) = (before.into_iter(), after.into_iter());
        loop {
            let change = Change {
                symbol: symbol.clone(),
                before: before.next(),
                after: after.next(),
            };
            if change.before.is_none() && change.after.is_none() {
                break;
            }
            result.push(change);
        }
    }
    result
}

/// A class body or a task block, not a method.
fn is_body(within: &str) -> bool {
    !within.contains(['#', '.'])
}

fn split(symbol: &str) -> (&str, &str) {
    symbol
        .find(['#', '.'])
        .map_or((symbol, ""), |i| (&symbol[..i], &symbol[i + 1..]))
}

/// Ruby lookup through the enclosing modules. Ancestors are unknown, so an
/// unresolved name counts if it can spell the owner.
fn names_owner(name: &str, within: &str, owner: &str, constants: &BTreeSet<String>) -> bool {
    if let Some(absolute) = name.strip_prefix("::") {
        return absolute == owner;
    }
    let mut scope = split(within).0;
    while !scope.is_empty() {
        let candidate = format!("{scope}::{name}");
        if constants.contains(&candidate) {
            return candidate == owner;
        }
        scope = scope.rsplit_once("::").map_or("", |(outer, _)| outer);
    }
    owner == name || (!constants.contains(name) && owner.ends_with(&format!("::{name}")))
}

fn is_constant(receiver: &str) -> bool {
    receiver
        .trim_start_matches("::")
        .split("::")
        .all(|s| s.starts_with(|c: char| c.is_ascii_uppercase()))
        && receiver
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_:".contains(&b))
}

/// `Mixer` in `Mixer.new(pump)`, if nothing follows the arguments.
fn instantiated(receiver: &str) -> Option<&str> {
    let (class, arguments) = receiver.split_once(".new")?;
    let mut depth = 0;
    let end = arguments.find(|c| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        depth == 0
    });
    let complete = arguments.starts_with('(') && end == Some(arguments.len() - 1);
    (arguments.is_empty() || complete).then_some(class)
}

#[derive(PartialEq)]
enum Receiver {
    Owner,
    Unknown,
    OtherConstant,
}
fn receiver(u: &Usage, owner: &str, constants: &BTreeSet<String>) -> Receiver {
    let text = u.receiver.as_deref();
    match text.and_then(instantiated).or(text) {
        None | Some("self") if split(&u.within).0 == owner => Receiver::Owner,
        Some(r) if is_constant(r) => {
            if names_owner(r, &u.within, owner, constants) {
                Receiver::Owner
            } else {
                Receiver::OtherConstant
            }
        }
        _ => Receiver::Unknown,
    }
}

const DIRTY: [(&str, &str); 7] = [
    ("saved_change_to_", "?"),
    ("saved_change_to_", ""),
    ("will_save_change_to_", "?"),
    ("", "_previously_changed?"),
    ("", "_changed?"),
    ("", "_before_last_save"),
    ("", "_was"),
];
/// The column that an Active Record change predicate asks about.
fn dirty_column(name: &str) -> Option<&str> {
    DIRTY
        .iter()
        .find_map(|(start, end)| name.strip_prefix(start)?.strip_suffix(end))
}

fn is_hook(name: &str) -> bool {
    const EVENTS: [&str; 7] = [
        "save",
        "create",
        "update",
        "destroy",
        "validation",
        "commit",
        "rollback",
    ];
    name.starts_with("validate")
        || ["before_", "after_", "around_"]
            .iter()
            .filter_map(|p| name.strip_prefix(p))
            .any(|event| EVENTS.iter().any(|e| event.starts_with(e)))
}

/// Mentions without a counterpart in the base. The line does not count.
fn added(before: &[Mention], after: Vec<Mention>) -> Vec<Mention> {
    let key = |m: &Mention| Mention {
        line: 0,
        ..m.clone()
    };
    let mut old: Vec<_> = before.iter().map(key).collect();
    after
        .into_iter()
        .filter(|m| match old.iter().position(|o| *o == key(m)) {
            Some(i) => {
                old.swap_remove(i);
                false
            }
            None => true,
        })
        .collect()
}

/// Columns that new callbacks, validations and change predicates depend on.
fn watched(bodies: &[(bool, Vec<Mention>)], changes: &[Change]) -> BTreeSet<String> {
    let mut columns = BTreeSet::new();
    for (hooks, mentions) in bodies {
        for m in mentions {
            if let Some(column) = dirty_column(&m.name) {
                columns.insert(column.to_owned());
            } else if *hooks
                && m.kind != MentionKind::Send
                && m.via.as_deref().is_none_or(is_hook)
                && is_body(&m.within)
            {
                columns.insert(m.name.clone());
            }
        }
    }
    let predicates = |m: &Method| -> BTreeSet<String> {
        m.sites
            .iter()
            .filter_map(|s| dirty_column(&s.name).map(str::to_owned))
            .collect()
    };
    for change in changes {
        let Some(after) = &change.after else { continue };
        let old = change.before.as_ref().map(|b| predicates(&b.method));
        columns.extend(
            predicates(&after.method)
                .into_iter()
                .filter(|c| old.as_ref().is_none_or(|o| !o.contains(c))),
        );
    }
    columns
}

fn report(before: &View<'_>, after: &View<'_>) -> Result<Value> {
    let (old, new) = (before.manifest()?, after.manifest()?);
    let paths: BTreeSet<_> = old
        .keys()
        .chain(new.keys())
        .filter(|p| old.get(*p) != new.get(*p))
        .collect();
    let mut definitions = Definitions::new();
    let mut files = vec![];
    let mut bodies = vec![];
    for path in &paths {
        let (a, b) = (before.file(path)?, after.file(path)?);
        for (side, methods) in [a.methods, b.methods].into_iter().enumerate() {
            for m in methods {
                let entry = definitions.entry(m.method.symbol.0.clone()).or_default();
                entry[side].push(m);
            }
        }
        files.push((*path, b.notes));
        let hooks = b.mentions.iter().any(|m| is_hook(&m.name));
        bodies.push((hooks, added(&a.mentions, b.mentions)));
    }
    let changes = changes(definitions);
    let changed: BTreeSet<_> = changes.iter().map(|c| c.symbol.as_str()).collect();
    let constants = after.constants()?;
    let in_diff = |path: &String, within: &str| {
        changed.contains(within) || (is_body(within) && paths.contains(path))
    };
    let shown = |u: &Usage| {
        let mut v = json!(u);
        if in_diff(&u.path, &u.within) {
            v["in_diff"] = json!(true);
        }
        v
    };

    let mut methods = vec![];
    let mut listed = BTreeSet::new();
    for change in &changes {
        let hit = change.current();
        let (owner, name) = split(&change.symbol);
        let (mut direct, mut unknown, mut other) = (vec![], vec![], 0);
        for u in after.usages(name)? {
            match receiver(&u, owner, &constants) {
                Receiver::Owner => direct.push(u),
                Receiver::Unknown => unknown.push(u),
                Receiver::OtherConstant => other += 1,
            }
        }
        let mut omitted = direct.len().saturating_sub(LIMIT);
        direct.truncate(LIMIT);
        for u in &direct {
            listed.insert((owner, u.path.clone(), u.line, u.name.clone()));
        }
        let caller = |u: &Usage| {
            let mut v = shown(u);
            v.as_object_mut().unwrap().remove("name");
            v
        };
        let mut callers: Vec<_> = direct.iter().map(caller).collect();
        // A sample of a frequent name such as `call` or `name` is only noise.
        if unknown.len() <= LIMIT {
            callers.extend(unknown.iter().map(|u| {
                let mut v = caller(u);
                v["unresolved_receiver"] = json!(true);
                v
            }));
        } else {
            omitted += unknown.len();
        }
        let mut entry = json!({"symbol":change.symbol,"change":change.kind(),"path":hit.path,
            "line":hit.method.span.line,"callers":callers,
            "omitted":omitted,"other_constant_receivers":other});
        if let Some(limitation) = &hit.method.limitation {
            entry["limitation"] = json!(limitation);
        }
        if let (Some(a), Some(b)) = (&change.before, &change.after) {
            let signature = |m: &Located| m.method.arena.scopes[0].parameter_source.clone();
            if signature(a) != signature(b) {
                entry["parameters"] = json!({"before":signature(a),"after":signature(b)});
            }
        }
        methods.push(entry);
    }

    let owners: BTreeSet<_> = changed.iter().map(|s| split(s).0).collect();
    let mut classes = vec![];
    for owner in owners.into_iter().filter(|o| *o != "Object") {
        let segment = owner.rsplit("::").next().unwrap_or(owner);
        let mut uses = after.constant_usages(segment)?;
        uses.retain(|u| {
            receiver(u, owner, &constants) == Receiver::Owner
                && !listed.contains(&(owner, u.path.clone(), u.line, u.name.clone()))
        });
        let omitted = uses.len().saturating_sub(LIMIT);
        uses.truncate(LIMIT);
        if !uses.is_empty() {
            classes.push(json!({"owner":owner,"omitted":omitted,
                "uses":uses.iter().map(shown).collect::<Vec<_>>()}));
        }
    }

    let files: Vec<_> = files
        .into_iter()
        .map(|(path, notes)| {
            let count = changes.iter().filter(|c| c.current().path == *path).count();
            json!({"path":path,"change":kind(old.contains_key(path),new.contains_key(path)),
                "methods":count,"notes":notes})
        })
        .collect();
    Ok(json!({"files":files,"methods":methods,"classes":classes,
    "callback_skips":callback_skips(after, &watched(&bodies, &changes), in_diff)?,
    "limits":[
        "Callers match by spelling. An unresolved receiver can be a different class.",
        "Only .rb and .rake files in app/ and lib/ are read. Templates, config and specs can hold more callers."
    ]}))
}

fn callback_skips(
    view: &View<'_>,
    watched: &BTreeSet<String>,
    in_diff: impl Fn(&String, &str) -> bool,
) -> Result<Value> {
    let mut inside = vec![];
    let mut elsewhere = vec![];
    let mut unknown_columns = 0;
    for hit in view.sending(&bulk_write::SELECTORS)? {
        for write in bulk_writes(&hit.method) {
            let mut v = json!(write);
            v["in"] = json!(hit.method.symbol);
            v["path"] = json!(hit.path);
            if in_diff(&hit.path, &hit.method.symbol.0) {
                inside.push(v);
                continue;
            }
            let Some(columns) = &write.columns else {
                unknown_columns += 1;
                continue;
            };
            let matched: Vec<_> = columns.iter().filter(|c| watched.contains(*c)).collect();
            if !matched.is_empty() {
                v["matched"] = json!(matched);
                elsewhere.push((matched.len(), v));
            }
        }
    }
    // Class bodies and task blocks keep only the names of their sends.
    for selector in bulk_write::SELECTORS {
        for u in view.usages(selector)? {
            if !is_body(&u.within) || u.via.is_some() {
                continue;
            }
            if in_diff(&u.path, &u.within) {
                inside.push(
                    json!({"selector":selector,"receiver":u.receiver,"line":u.line,
                    "columns":null,"in":u.within,"path":u.path}),
                );
            } else {
                unknown_columns += 1;
            }
        }
    }
    elsewhere.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    let omitted = elsewhere.len().saturating_sub(LIMIT);
    let elsewhere: Vec<_> = elsewhere.into_iter().take(LIMIT).map(|(_, v)| v).collect();
    Ok(
        json!({"in_diff":inside,"watched":watched,"elsewhere":elsewhere,"omitted":omitted,
        "elsewhere_with_unknown_columns":unknown_columns}),
    )
}
