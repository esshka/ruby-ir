//! Compile a restricted, ordered Pattern IR into the inputs of the renderers.
//! The numbers below are lexical slot positions and child indices, never
//! expression IDs, term IDs, method names or positions in an application file.
use ir_core::{ExprId, Method};
use serde_json::Value;

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy)]
struct Term<'a> {
    table: &'a Value,
    node: &'a Value,
}
impl<'a> Term<'a> {
    fn at(table: &'a Value, id: &Value) -> Result<Self> {
        let node = &table[id.as_u64().ok_or("invalid_term")? as usize];
        if !node.is_object() {
            return Err("missing_term");
        }
        Ok(Self { table, node })
    }
    fn head(self) -> &'a Value {
        &self.node["head"]
    }
    fn children(self) -> &'a [Value] {
        self.node["children"]
            .as_array()
            .expect("Pattern IR children")
    }
    fn child(self, i: usize) -> Result<Self> {
        Self::at(self.table, &self.node["children"][i])
    }
    fn is(self, k: &str, n: usize) -> bool {
        self.head()["kind"] == k && self.children().len() == n
    }
    fn read(self, slot: usize, depth: usize) -> bool {
        self.is("read", 0) && self.head()["slot"] == slot && self.head()["depth"] == depth
    }
    fn write(self, slot: usize, depth: usize, op: &str) -> bool {
        self.is("write", 1)
            && self.head()["slot"] == slot
            && self.head()["depth"] == depth
            && self.head()["operator"] == op
    }
    fn call(self, receiver: bool, n: usize, block: bool) -> Option<&'a str> {
        let h = self.head();
        (self.is("call", n + usize::from(receiver) + usize::from(block))
            && h["receiver"] == receiver
            && h["arity"] == n
            && h["block"] == block
            && h["safe"] == false
            && h["setter"] == false)
            .then(|| h["selector"].as_str())
            .flatten()
    }
    fn block_body(self, arity: usize) -> Result<Self> {
        if !self.is("block", 1) {
            return Err("expected_block");
        }
        let s = self.child(0)?;
        let slots = s.head()["slots"].as_array().ok_or("missing_slots")?;
        if !s.is("scope", 1)
            || s.head()["scope_kind"] != "block"
            || slots.len() != arity
            || !slots
                .iter()
                .all(|slot| slot["role"] == "parameter" && slot["default"] == false)
        {
            return Err("unsupported_block_signature");
        }
        s.child(0)
    }
    fn literal(self) -> bool {
        self.is("literal", 0)
            && matches!(
                self.head()["form"].as_str(),
                Some(
                    "integer_node"
                        | "string_node"
                        | "symbol_node"
                        | "nil_node"
                        | "false_node"
                        | "true_node"
                        | "float_node"
                )
            )
    }
    fn array(self) -> bool {
        self.head()["kind"] == "group"
            && self.head()["form"] == "array_node"
            && (0..self.children().len())
                .all(|i| self.child(i).is_ok_and(|v| v.literal() || v.array()))
    }
    fn guard(self, selector: &str, actions: usize) -> Result<bool> {
        if !self.is("branch", actions + 1)
            || self.head()["no"] != 0
            || self.head()["yes"] != actions
        {
            return Ok(false);
        }
        let p = self.child(0)?;
        Ok(p.call(true, 1, false) == Some(selector)
            && p.child(0)?.read(4, 1)
            && p.child(1)?.read(1, 1))
    }
}

pub struct Side {
    pub seed: ExprId,
    pub action: ExprId,
    pub iterator: String,
    pub params: [String; 3],
    pub result: String,
    pub counter: String,
    pub collection: String,
    pub row: String,
}

pub struct Plan {
    pub sides: [Side; 2],
    pub loader: String,
    pub seed_hole: usize,
    pub action_hole: usize,
}

pub fn plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn hole<'a>(ir: &'a Value, node: Term<'a>, kind: &str) -> Result<(&'a Value, usize)> {
    if !node.is("hole", 0) {
        return Err("expected_variation");
    }
    let id = node.head()["id"].as_u64().ok_or("missing_hole")? as usize;
    let v = &ir["variables"][id];
    if v["id"] != id
        || v["occurrences"].as_array().map(Vec::len) != Some(1)
        || v["occurrences"][0]["kind"] != kind
    {
        return Err("unsupported_variation");
    }
    Ok((v, id))
}

fn side(m: &Method, key: &str, ir: &Value, seed: &Value, action: &Value) -> Result<Side> {
    let a = Term::at(&ir["terms"], &seed[key])?;
    if !a.array() {
        return Err("expected_fresh_literal_array");
    }
    let send = Term::at(&ir["terms"], &action[key])?;
    let (selector, count) = match send.call(true, 0, true) {
        Some("each") => ("each", 1),
        Some("each_with_index") => ("each_with_index", 2),
        _ => return Err("unsupported_row_iterator"),
    };
    if !send.child(0)?.read(0, 0) {
        return Err("unexpected_row_receiver");
    }
    let body = send.child(1)?.block_body(count)?;
    if !body.is("sequence", 1) {
        return Err("unsupported_row_body");
    }
    let append = body.child(0)?;
    if append.call(true, 1, false) != Some("<<") || !append.child(0)?.read(3, 2) {
        return Err("expected_result_append");
    }
    let value = append.child(1)?;
    let valid = if count == 1 {
        value.read(0, 0)
    } else {
        value.is("group", 2)
            && value.head()["form"] == "array_node"
            && value.child(0)?.read(0, 0)
            && value.child(1)?.read(1, 0)
    };
    if !valid {
        return Err("unsupported_element_shape");
    }
    let expr = |v: &Value| {
        v["occurrences"][0][key]["at"]["expr"]
            .as_u64()
            .map(|i| ExprId(i as usize))
            .ok_or("missing_hole_span")
    };
    let name = |scope: usize, i: usize| {
        m.arena.bindings[m.arena.scopes[scope].bindings[i].0]
            .name
            .clone()
    };
    if m.arena.bindings.iter().any(|b| !plain(&b.name)) {
        return Err("unsupported_binding_name");
    }
    Ok(Side {
        seed: expr(seed)?,
        action: expr(action)?,
        iterator: selector.to_owned(),
        params: [name(0, 0), name(0, 1), name(0, 2)],
        result: name(0, 3),
        counter: name(0, 4),
        collection: name(0, 5),
        row: name(1, 0),
    })
}

pub fn recognize(ir: &Value, left: &Method, right: &Method) -> Result<Plan> {
    if ir["version"] != 1 || ir["metrics"]["variables"] != 2 || ir["metrics"]["occurrences"] != 2 {
        return Err("expected_two_single_use_variations");
    }
    let root = Term::at(&ir["terms"], &ir["root"])?;
    let slots = root.head()["slots"].as_array().ok_or("expected_method")?;
    if slots.len() != 6
        || !slots
            .iter()
            .enumerate()
            .all(|(i, s)| s["role"] == if i < 3 { "parameter" } else { "local" })
    {
        return Err("unsupported_method_slots");
    }
    let body = root.child(root.children().len() - 1)?;
    if !body.is("sequence", 5)
        || !body.child(0)?.write(3, 0, "=")
        || !body.child(1)?.write(4, 0, "=")
        || !body.child(2)?.write(5, 0, "=")
        || !body.child(4)?.read(3, 0)
    {
        return Err("unsupported_method_body");
    }
    let (seed, seed_hole) = hole(ir, body.child(0)?.child(0)?, "assigned_value")?;
    let zero = body.child(1)?.child(0)?;
    let load = body.child(2)?.child(0)?;
    let loader = load
        .call(false, 2, false)
        .filter(|s| plain(s))
        .ok_or("expected_loader")?;
    if !load.child(0)?.read(0, 0)
        || !load.child(1)?.read(2, 0)
        || !zero.is("literal", 0)
        || zero.head()["text"] != "0"
    {
        return Err("unsupported_setup");
    }
    let scan = body.child(3)?;
    if scan.call(true, 0, true) != Some("each") || !scan.child(0)?.read(5, 0) {
        return Err("expected_each");
    }
    let loop_body = scan.child(1)?.block_body(1)?;
    if !loop_body.is("sequence", 3) {
        return Err("unsupported_loop_body");
    }
    let inc = loop_body.child(0)?;
    let skip = loop_body.child(1)?;
    let pick = loop_body.child(2)?;
    if !inc.write(4, 1, "+=")
        || !inc.child(0)?.is("literal", 0)
        || inc.child(0)?.head()["text"] != "1"
        || !skip.guard("<", 1)?
        || !skip.child(1)?.is("jump", 0)
        || skip.child(1)?.head()["exit"] != "next"
        || !pick.guard("==", 2)?
        || !pick.child(2)?.is("jump", 0)
        || pick.child(2)?.head()["exit"] != "break"
    {
        return Err("unsupported_selection_protocol");
    }
    let (action, action_hole) = hole(ir, pick.child(1)?, "block_call")?;
    if !ir["links"].as_array().is_some_and(|links| {
        links.iter().any(|link| {
            link["kind"] == "result_receiver"
                && link["initializer"] == seed_hole
                && link["consumer"] == action_hole
        })
    }) {
        return Err("missing_result_link");
    }
    let sides = [
        side(left, "left", ir, seed, action)?,
        side(right, "right", ir, seed, action)?,
    ];
    if sides[0].iterator == sides[1].iterator {
        return Err("expected_different_iterators");
    }
    Ok(Plan {
        sides,
        loader: loader.to_owned(),
        seed_hole,
        action_hole,
    })
}
