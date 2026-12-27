//! Writes that Rails sends straight to SQL: no callbacks and no validations.
use ir_core::{ExprId, Method, Op};
use serde::Serialize;

/// `delete` and `insert` are not here: most of their sends go to a Hash or an Array.
pub const SELECTORS: [&str; 16] = [
    "decrement!",
    "decrement_counter",
    "delete_all",
    "delete_by",
    "increment!",
    "increment_counter",
    "insert!",
    "insert_all",
    "insert_all!",
    "touch_all",
    "update_all",
    "update_column",
    "update_columns",
    "update_counters",
    "upsert",
    "upsert_all",
];

#[derive(Serialize)]
pub struct BulkWrite<'a> {
    pub selector: &'a str,
    pub receiver: Option<&'a str>,
    pub line: usize,
    /// Absent if the arguments do not name the columns.
    pub columns: Option<Vec<String>>,
}

pub fn bulk_writes(m: &Method) -> Vec<BulkWrite<'_>> {
    let mut writes: Vec<_> = m
        .arena
        .exprs
        .iter()
        .filter_map(|e| {
            let Op::Call { site, args, .. } = &e.op else {
                return None;
            };
            let site = &m.sites[*site];
            if !SELECTORS.contains(&site.name.as_str()) {
                return None;
            }
            let mut columns = vec![];
            // The other argument of `update_column(:state, :open)` is the value.
            let named = if site.name == "update_column" {
                1
            } else {
                args.len()
            };
            for &arg in args.iter().take(named) {
                collect(m, arg, &mut columns);
            }
            let deletes = site.name.starts_with("delete");
            Some(BulkWrite {
                selector: &site.name,
                receiver: site.receiver.as_deref(),
                line: site.span.line,
                columns: (deletes || !columns.is_empty()).then_some(columns),
            })
        })
        .collect();
    writes.sort_by_key(|w| w.line);
    writes
}

fn collect(m: &Method, id: ExprId, columns: &mut Vec<String>) {
    let mut add = |name: &str| {
        let name = name.trim_matches([':', '"', '\'']);
        if !name.is_empty() && !columns.iter().any(|c| c == name) {
            columns.push(name.into());
        }
    };
    match &m.arena.exprs[id.0].op {
        Op::Literal { form, text } if form == "symbol_node" => add(text),
        // `update_all("a = 1, b = 2")`: the last word before each `=`.
        Op::Literal { form, text } if form == "string_node" => {
            let parts: Vec<_> = text.split('=').collect();
            for part in &parts[..parts.len() - 1] {
                let word = part.trim_end();
                let start = word
                    .rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .map_or(0, |i| i + 1);
                add(&word[start..]);
            }
        }
        Op::Group { form, items, .. } if form == "assoc_node" => {
            if let Some(Op::Literal { text, .. }) = items.first().map(|k| &m.arena.exprs[k.0].op) {
                add(text)
            }
        }
        Op::Group { items, .. } => {
            for &item in items {
                collect(m, item, columns);
            }
        }
        _ => {}
    }
}
