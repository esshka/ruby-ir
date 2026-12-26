//! Read original spans once, build alternative full files in memory, and
//! validate each through the same Prism adapter that produced the snapshot.
use super::{pattern, proposals};
use anyhow::{Context, Result, ensure};
use ir_analysis::design::realization::equivalence::{self, Verdict, Verification};
use ir_analysis::design::realization::{self, Costs, Fragment, Plan, Side, Strategy, Variant};
use ir_core::{ExprId, Frontend, Located, Method};
use ir_prism::Prism;
use ir_store::View;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn slice<'a>(src: &'a str, m: &Method, e: ExprId) -> Result<&'a str> {
    let span = m.arena.exprs[e.0].span;
    src.get(span.start..span.end)
        .context("invalid_expression_span")
}

struct Site<'a> {
    indent: &'a str,
    start: usize,
    end: usize,
    fragment: Fragment<'a>,
}

fn site<'a>(src: &'a str, m: &'a Method, s: &Side) -> Result<Site<'a>> {
    let (_, name) = m
        .symbol
        .0
        .split_once('#')
        .context("expected_instance_method")?;
    ensure!(realization::plain(name), "unsupported_method_name");
    let span = m.span;
    let text = src
        .get(span.start..span.end)
        .context("invalid_definition_span")?;
    let start = src[..span.start].rfind('\n').map_or(0, |pos| pos + 1);
    let indent = &src[start..span.start];
    ensure!(
        indent.bytes().all(|b| b == b' ') && src[span.end..].starts_with('\n'),
        "expected_standalone_def"
    );
    let signature = text.lines().next().context("missing_signature")?;
    let params = m.arena.scopes[0]
        .parameter_source
        .as_deref()
        .context("missing_parameters")?;
    ensure!(
        signature == format!("def {name}({params})")
            && !text.contains('#')
            && !text.contains("<<~")
            && !text.contains("<<-"),
        "expected_simple_uncommented_def"
    );
    let seed = slice(src, m, s.seed)?;
    let action = slice(src, m, s.action)?;
    ensure!(
        !seed.contains('\n') && !action.contains('\n'),
        "multiline_substitution"
    );
    Ok(Site {
        start,
        end: span.end + 1,
        indent,
        fragment: Fragment {
            name,
            signature,
            seed,
            action,
        },
    })
}

struct Edit<'a> {
    sites: [Site<'a>; 2],
    src: &'a str,
    path: &'a str,
}
impl Edit<'_> {
    fn apply(&self, v: &Variant) -> (String, String) {
        let [a, b] = &self.sites;
        let (first, last, i, j) = if a.start < b.start {
            (a, b, 0, 1)
        } else {
            (b, a, 1, 0)
        };
        let src = self.src;
        let prefix = &src[..first.start];
        let suffix = &src[last.end..];
        let old = &src[first.start..last.end];
        let indent = |text: &str| {
            text.lines()
                .map(|l| {
                    if l.is_empty() {
                        "\n".to_owned()
                    } else {
                        format!("{}{l}\n", first.indent)
                    }
                })
                .collect::<String>()
        };
        let replacement = format!(
            "{}{}{}\n{}",
            indent(&v.wrappers[i]),
            &src[first.end..last.start],
            indent(&v.wrappers[j]),
            indent(&v.support)
        );
        let changed = format!("{prefix}{replacement}{suffix}");
        let path = self.path;
        let before: Vec<_> = prefix.lines().rev().take(3).collect();
        let after: Vec<_> = suffix.lines().take(3).collect();
        let start = prefix.lines().count() - before.len() + 1;
        let context = before.len() + after.len();
        let mut patch = format!(
            "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -{start},{} +{start},{} @@\n",
            old.lines().count() + context,
            replacement.lines().count() + context
        );
        for (mark, line) in before
            .into_iter()
            .rev()
            .map(|l| (' ', l))
            .chain(old.lines().map(|l| ('-', l)))
            .chain(replacement.lines().map(|l| ('+', l)))
            .chain(after.into_iter().map(|l| (' ', l)))
        {
            patch.push(mark);
            patch.push_str(line);
            patch.push('\n');
        }
        (changed, patch)
    }
}

// Inheritance is unknown, so a name that occurs anywhere can be the one that
// the generated code would replace or hide.
fn check_names(view: &View<'_>, src: &str, v: &Variant, plan: &Plan) -> Result<()> {
    if let Some(name) = &v.helper {
        ensure!(
            !src.contains(name) && !view.names().selector_in_use(name)? && plan.loader != *name,
            "helper_already_exists"
        );
        // A listed method becomes a singleton method, but the new helper does not.
        ensure!(
            src.lines()
                .map(|l| l.split('#').next().unwrap_or("").trim())
                .all(|l| !l.contains("module_function") || l == "module_function"),
            "module_function_list"
        );
    }
    for name in &v.constants {
        ensure!(
            name.starts_with(|c: char| c.is_ascii_uppercase())
                && !src.contains(name)
                && !view.names().constant_in_use(name)?,
            "constant_collision"
        );
    }
    ensure!(
        v.constants.iter().collect::<BTreeSet<_>>().len() == v.constants.len(),
        "constant_collision"
    );
    Ok(())
}

fn method<'a>(all: &'a [Method], symbol: &str) -> Result<&'a Method> {
    let mut found = all.iter().filter(|m| m.symbol.0 == symbol);
    let m = found.next().context("generated_definition_missing")?;
    ensure!(
        found.next().is_none() && m.limitation.is_none(),
        "generated_definition_ambiguous_or_opaque"
    );
    Ok(m)
}

fn occurrence(src: &str, m: &Method, wanted: &str) -> usize {
    m.arena
        .exprs
        .iter()
        .filter(|e| src.get(e.span.start..e.span.end) == Some(wanted))
        .count()
}

fn check_generated(
    edit: &Edit<'_>,
    src: &str,
    original: [&Method; 2],
    all: &[Method],
    v: &Variant,
    plan: &Plan,
) -> Result<(Costs, Verification)> {
    let mut methods = vec![];
    for before in original {
        let after = method(all, &before.symbol.0)?;
        ensure!(
            before.arena.scopes[0].parameter_source == after.arena.scopes[0].parameter_source,
            "changed_signature"
        );
        methods.push(after);
    }
    for symbol in &v.added_symbols {
        methods.push(method(all, symbol)?);
    }
    for (i, site) in edit.sites.iter().enumerate() {
        let (seed, action) = match v.strategy {
            Strategy::ProjectionStrategy => (methods[2 + 2 * i], methods[3 + 2 * i]),
            _ => (methods[i], methods[i]),
        };
        ensure!(
            occurrence(src, seed, site.fragment.seed) == 1
                && occurrence(src, action, site.fragment.action) == 1,
            "substitution_replay_failed"
        );
        if v.strategy == Strategy::ProjectionStrategy {
            ensure!(
                methods[i]
                    .sites
                    .iter()
                    .any(|s| s.name == v.helper.as_deref().unwrap()
                        && src[s.span.start..s.span.end].contains(&v.constants[i])),
                "strategy_pair_mismatch"
            );
        }
    }
    let shared = methods.last().context("missing_shared_method")?;
    ensure!(
        realization::preserves_protocol(shared, &plan.sides[0], v.strategy),
        "changed_selection_protocol"
    );
    let expected_loaders = if v.strategy == Strategy::ReaderObject {
        2
    } else {
        1
    };
    ensure!(
        methods
            .iter()
            .flat_map(|m| &m.sites)
            .filter(|s| s.name == plan.loader)
            .count()
            == expected_loaders,
        "changed_loader_count"
    );
    let costs = Costs::measure(&methods, v.constants.len());
    ensure!(costs.entry_decisions == 0, "residual_entry_branch");
    Ok((costs, equivalence::verify(original, &methods, &plan.loader)))
}

fn prepare<'a>(src: &'a str, hits: [&'a Located; 2], plan: &Plan) -> Result<Edit<'a>> {
    let a = site(src, &hits[0].method, &plan.sides[0])?;
    let b = site(src, &hits[1].method, &plan.sides[1])?;
    ensure!(a.indent == b.indent, "different_lexical_context");
    let between = if a.start < b.start {
        src.get(a.end..b.start)
    } else {
        src.get(b.end..a.start)
    };
    ensure!(
        between.is_some_and(|s| s.trim().is_empty()),
        "expected_adjacent_definitions"
    );
    Ok(Edit {
        sites: [a, b],
        src,
        path: &hits[0].path,
    })
}

pub(super) fn query(
    view: &View<'_>,
    left: &str,
    right: Option<&str>,
    candidate: Option<usize>,
) -> Result<Value> {
    let pair = pattern::query(view, left, right, candidate)?;
    let skip = |reason: &str| {
        Ok(json!({"status":"skipped","reason":reason,"detail":pair["detail"],"variants":[]}))
    };
    if pair["status"] != "generalized" {
        return skip(pair["reason"].as_str().unwrap_or("pattern_unavailable"));
    }
    let right = pair["right"]["symbol"]
        .as_str()
        .context("missing partner")?;
    let (lhs, rhs) = (view.find(left)?, view.find(right)?);
    let ([l], [r]) = (lhs.as_slice(), rhs.as_slice()) else {
        return skip("expected_unique_definitions");
    };
    let Some((owner, _)) = left.split_once('#') else {
        return skip("expected_instance_methods");
    };
    if right.split_once('#').map(|(s, _)| s) != Some(owner) || l.path != r.path {
        return skip("expected_same_file_and_owner");
    }
    let ir = &pair["pattern"];
    let plan = match realization::recognize(ir, &l.method, &r.method) {
        Ok(p) => p,
        Err(reason) => return skip(reason),
    };
    let root = std::path::Path::new(&view.root).canonicalize()?;
    let src = proposals::source(&root, l)?;
    let edit = match prepare(&src, [l, r], &plan) {
        Ok(e) => e,
        Err(e) => return skip(&e.to_string()),
    };
    let mut prism = Prism::start()?;
    ensure!(
        view.stats()?["frontend"] == prism.fingerprint(),
        "frontend_changed: reindex with the current Prism worker"
    );
    let original = [&l.method, &r.method];
    let baseline = Costs::measure(&original, 0);
    let mut entries = vec![("keep", baseline)];
    let mut variants = vec![];
    for strategy in realization::STRATEGIES {
        let v = plan.render(
            owner,
            [edit.sites[0].fragment, edit.sites[1].fragment],
            strategy,
        );
        let key = strategy.name();
        let mut check = || -> Result<_> {
            check_names(view, &src, &v, &plan)?;
            let (changed, patch) = edit.apply(&v);
            let parsed = prism.parse(edit.path, &changed)?;
            let costs = check_generated(&edit, &changed, original, &parsed.methods, &v, &plan)?;
            Ok((costs, patch))
        };
        let ((costs, verification), patch) = match check() {
            Ok(ok) => ok,
            Err(e) => {
                variants.push(
                    json!({"strategy":key,"status":"blocked","reason":e.to_string(),"patch":null}),
                );
                continue;
            }
        };
        let allowed = verification.verdict == Verdict::BoundedEquivalent;
        let status = match verification.verdict {
            Verdict::BoundedEquivalent => "review",
            Verdict::Different => "behavior_changed",
            Verdict::Unknown => "unverified",
        };
        let mut review = vec![
            "dispatch_and_visibility",
            "block_stack_and_exceptions",
            "fresh_result_per_call",
        ];
        if !allowed {
            review.push("inspect_behavioral_evidence");
        }
        if !v.constants.is_empty() {
            review.push("constant_resolution_and_loading");
        }
        if strategy == Strategy::ReaderObject {
            review.push("reader_construction_and_lifetime");
        }
        if strategy == Strategy::ProjectionStrategy {
            review.push("strategy_dispatch_and_pairing");
        }
        variants.push(json!({"strategy":key,"status":status,
            "behavior":verification.verdict,"verification":verification,"review":review,"helper":v.helper,"constants":v.constants,"added_symbols":v.added_symbols,
            "wrappers":v.wrappers,"support":v.support,
            "checks":{"reparsed":true,"signatures":true,"hole_fragments":true,"selection_loop":true},
            "costs":costs,"delta":costs.delta(&entries[0].1),"patch":allowed.then_some(patch)}));
        if allowed {
            entries.push((key, costs));
        }
    }
    Ok(
        json!({"status":"evaluated","selection":pair["selection"],"left":pair["left"],"right":pair["right"],
        "pattern":{"version":ir["version"],"root":ir["root"],"seed":plan.seed_hole,"action":plan.action_hole,
            "links":ir["links"],"replay":ir["replay"],"loader":plan.loader,"iterators":[plan.sides[0].iterator,plan.sides[1].iterator]},
        "verification_model":equivalence::model(),"baseline":entries[0].1,"variants":variants,"ranking":realization::comparison(&entries)}),
    )
}
