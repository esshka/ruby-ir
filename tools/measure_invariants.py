"""Inventory invariant candidates for definitions with captured local writes."""
import argparse
from collections import Counter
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

matches = {}
counts, laws, gaps, reasons = Counter(), Counter(), Counter(), Counter()
for symbol in sorted(set(methods.values())):
    output = json.loads(subprocess.check_output(
        [args.binary, "--db", args.db, "invariants", symbol]))
    assert output["snapshot"] == snapshot
    for hit in output["data"]["definitions"]:
        if hit["key"] not in methods:
            continue
        report = hit["invariants"]
        counts[report["status"]] += 1
        if report["status"] == "unknown":
            reasons[report["limitation"]["reason"]] += 1
            assert "discoveries" not in report
            continue
        counts["with_candidates"] += any(x["candidates"] for x in report["discoveries"])
        for d in report["discoveries"]:
            if d["candidates"]:
                matches.setdefault(symbol, []).append(d["name"])
            laws.update(c["law"] for c in d["candidates"])
            gaps.update(d["gaps"])
            for c in d["candidates"]:
                assert c["status"] == "conditional_candidate"
                assert c["requires"]
                for i in c["stability_groups"]:
                    assert report["stability_groups"][i]["status"] == "conditional"
assert counts["modeled"] + counts["unknown"] == len(methods)
print(json.dumps(dict(snapshot=snapshot, definitions_with_captured_write=len(methods),
                      counts=counts, methods=matches, laws_by_slot=laws, gaps=gaps, reasons=reasons),
                 indent=2, sort_keys=True))
