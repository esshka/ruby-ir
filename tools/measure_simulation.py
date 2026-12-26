"""Check projected cuts and value routes across methods with captured writes."""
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

seen, matches, skipped = set(), [], Counter()


def check_plan(sim, scenario):
    plan = scenario["plan"]
    a = sim["allocation"]
    moved = set(plan["moved"])
    assert set(scenario["caller"]) == set(range(len(sim["units"]))) - moved
    guards = {g["unit"] for g in a["guards"]}
    cut = scenario["cut"]
    transfers = {v["edge"]: v for v in scenario["transfers"]}
    expected = set()
    for i, edge in enumerate(sim["edges"]):
        src, dst = edge["from"], edge["to"]
        if src in guards and edge["kind"] == "control":
            src = a["iterator"]
        cross = (src in moved) != (dst in moved)
        assert (i in cut["crossing"]) == cross
        assert (i in cut["internal"]) != cross
        if cross and "binding" in edge:
            expected.add(i)
            transfer = transfers[i]
            port = scenario["interfaces"][transfer["interface"]]
            assert (transfer["binding"], transfer["value"]) == (edge["binding"], edge["value"])
            if transfer["channel"] == "argument":
                assert port["unit"] == dst and edge["binding"] in port["inputs"]
            else:
                assert port["unit"] == src and edge["binding"] == port["result"]
    assert set(transfers) == expected
    if plan["state"] is not None:
        assert plan["state"] == a["state"] and plan["state"] not in cut["bindings"]
        assert scenario["state"]["writer"] in moved
        assert set(scenario["state"]["readers"]) <= moved
    assert scenario["schedule"][-2]["owner"] == "caller"
    assert scenario["schedule"][-1]["when"] == "effect_succeeded"
    assert all(event["value"] == a["value"] for event in scenario["schedule"][-3:])
    assert scenario["metrics"]["amount_transfers"] == len(scenario["amount_path"])


for symbol in sorted(set(methods.values())):
    out = json.loads(subprocess.check_output([args.binary, "--db", args.db, "simulate", symbol]))
    assert out["snapshot"] == snapshot
    for hit in out["data"]["definitions"]:
        key = hit["key"]
        if key not in methods:
            continue
        assert key not in seen and methods[key] == symbol
        seen.add(key)
        sim = hit["simulation"]
        if sim["status"] != "modeled":
            skipped[sim["limitation"]["reason"]] += 1
            assert not sim["scenarios"]
            continue
        status = {}
        for scenario in sim["scenarios"]:
            status[scenario["plan"]["name"]] = scenario["status"]
            if scenario["status"] == "blocked":
                assert scenario["blockers"] and "metrics" not in scenario
            else:
                check_plan(sim, scenario)
        matches.append(dict(symbol=symbol, key=key, status=status))

assert seen == set(methods)
print(json.dumps(dict(snapshot=snapshot, definitions_with_captured_write=len(seen),
                      matches=matches, skipped=skipped), indent=2, sort_keys=True))
