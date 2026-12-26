"""Check structural responsibility graphs on every definition with a captured write."""
from collections import Counter
import argparse
import json
from pathlib import Path
import sqlite3
import subprocess

parser = argparse.ArgumentParser()
parser.add_argument("binary")
parser.add_argument("db", type=Path)
args = parser.parse_args()
methods = {}
with sqlite3.connect(args.db.resolve().as_uri() + "?mode=ro", uri=True) as db:
    db.execute("BEGIN")
    snapshot, = db.execute("SELECT snapshot FROM meta").fetchone()
    for path, sha, start, symbol, payload in db.execute(
            "SELECT path,sha256,start_byte,symbol,payload FROM methods JOIN files USING(path)"):
        if any(e["op"]["kind"] == "write" and e["op"]["depth"] > 0
               for e in json.loads(payload)["arena"]["exprs"]):
            methods[f"{path}@{sha}:{start}"] = symbol

seen = set()
kinds, links, limitations = Counter(), Counter(), Counter()
shared_steps = modeled = contracts = boundaries = with_laws = 0
for symbol in sorted(set(methods.values())):
    out = json.loads(subprocess.check_output([args.binary, "--db", args.db, "responsibilities", symbol]))
    assert out["snapshot"] == snapshot
    for hit in out["data"]["definitions"]:
        key = hit["key"]
        if key not in methods:
            continue
        assert key not in seen and methods[key] == symbol
        seen.add(key)
        d = hit["responsibilities"]
        owner = {}
        for i, unit in enumerate(d["units"]):
            assert i == unit["id"] and set(unit["roots"]) <= set(unit["expressions"])
            for e in unit["expressions"]:
                assert e not in owner, (key, e)
                owner[e] = i
            assert all(owner[o["expr"]] == i for o in unit["observations"])
            for role in unit["contract_roles"]:
                path = d["state_paths"][role["contract"]]
                assert i in path["units_by_role"][role["role"]]
        if d["status"] == "lexical_only":
            assert not any(d[k] for k in ("edges", "boundaries", "state_paths", "state_contracts"))
            limitations[d["limitation"]["reason"]] += 1
            continue
        assert d["status"] == "modeled"
        modeled += 1
        kinds.update(u["kind"] for u in d["units"])
        for edge in d["edges"]:
            links[edge["kind"]] += 1
            src, dest = d["units"][edge["from"]], d["units"][edge["to"]]
            if edge["kind"] in ("data", "loop_carried"):
                assert owner[edge["definition"]] == src["id"] and owner[edge["read"]] == dest["id"]
                assert edge["binding"] in src["outputs"] and edge["binding"] in dest["inputs"]
                assert (edge["via_repeat"] is not None) == (edge["kind"] == "loop_carried")
        assert len(d["state_paths"]) == len(d["state_contracts"])
        for path in d["state_paths"]:
            contract = d["state_contracts"][path["contract"]]
            for step in path["shared_steps"]:
                shared_steps += 1
                tr = contract["transitions"][step["transition"]]
                assert (tr["guard"], tr["decrement"]) == (step["guard"], step["value"])
                assert d["units"][step["update"]]["kind"] == "captured_update"
                assert set(step["sends"]) <= set(path["units_by_role"]["shared_argument"])
        contracts += len(d["state_paths"])
        with_laws += sum(bool(c["candidates"]) for c in d["state_contracts"])
        boundaries += len(d["boundaries"])
        for b in d["boundaries"]:
            uses = {e["to"] for e in d["edges"] if e["kind"] == "data" and e["from"] == b["unit"]
                    and e["binding"] == b["output"] and e["value"] == b["value"]}
            assert len(b["consumers"]) >= 2 and set(b["consumers"]) <= uses
assert seen == set(methods)
print(json.dumps(dict(snapshot=snapshot, definitions_with_captured_write=len(seen), modeled=modeled,
                      lexical_only=limitations, modeled_unit_kinds=kinds, edges=links,
                      state_contracts=contracts, contracts_with_candidates=with_laws,
                      boundaries=boundaries, shared_steps=shared_steps), indent=2, sort_keys=True))
