"""Recompute assignment frontiers independently on the captured-write population."""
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
stats, modes, blocked, partial = Counter(), Counter(), Counter(), Counter()


def dominates(x, y):
    assert x.keys() == y.keys()
    return x != y and all(x[k] <= v for k, v in y.items())


for symbol in sorted(set(methods.values())):
    out = json.loads(subprocess.check_output([args.binary, "--db", args.db, "assignments", symbol]))
    assert out["snapshot"] == snapshot
    for hit in out["data"]["definitions"]:
        key = hit["key"]
        if key not in methods:
            continue
        assert key not in seen and methods[key] == symbol
        seen.add(key)
        d = hit["assignments"]
        if d["status"] != "modeled":
            partial[d["limitation"]["reason"]] += 1
            assert not d["units"] and not d["candidates"]
            continue
        stats["modeled"] += 1
        hosts = {h["id"]: h for h in d["candidates"]}
        assert len(hosts) == len(d["candidates"])
        for u in d["units"]:
            stats["units"] += 1
            costs = {}
            for p in u["placements"]:
                name = p["candidate"]
                host = hosts[name]
                if p["status"] == "blocked":
                    assert p["blockers"] and not p["costs"] and name not in u["frontier"]
                    stats["blocked"] += 1
                    blocked.update(p["blockers"])
                    continue
                assert not p["blockers"] and not host["blockers"]
                if name != "keep":
                    modes[host["mode"]] += 1
                    assert p["status"] == "review" and "behavior_unverified" in p["review"]
                    assert not u["move_blockers"]
                    assert p["arguments"] == [b for b in u["inputs"] if b != host["binding"]]
                else:
                    assert p["status"] == "baseline"
                costs[name] = p["costs"]
            assert "keep" in costs
            better = {k: [o for o in costs if dominates(costs[o], costs[k])] for k in costs}
            assert u["frontier"] == [k for k in costs if not better[k]]
            for p in u["placements"]:
                assert p["dominated_by"] == better.get(p["candidate"], [])
            stats["units_with_review"] += len(costs) > 1
            stats["units_with_alternative_on_frontier"] += any(k != "keep" for k in u["frontier"])

assert seen == set(methods)
print(json.dumps(dict(snapshot=snapshot, definitions_with_captured_write=len(seen), summary=stats,
                      review_by_mode=modes, blockers=blocked, unavailable=partial), indent=2, sort_keys=True))
