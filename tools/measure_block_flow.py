"""Check graph invariants for each indexed definition with a block scope."""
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
with sqlite3.connect(args.db.resolve().as_uri() + "?mode=ro", uri=True) as db:
    db.execute("BEGIN")
    snapshot, = db.execute("SELECT snapshot FROM meta").fetchone()
    methods = {
        f"{path}@{sha}:{start}": symbol
        for path, sha, start, symbol, payload in db.execute(
            "SELECT path,sha256,start_byte,symbol,payload FROM methods JOIN files USING(path)")
        if len(json.loads(payload)["arena"]["scopes"]) > 1
    }

counts = Counter()
reasons = Counter()
selectors = Counter()
for symbol in sorted(set(methods.values())):
    out = json.loads(subprocess.check_output([args.binary, "--db", args.db, "block-flow", symbol]))
    assert out["snapshot"] == snapshot
    for record in out["data"]["definitions"]:
        if record["key"] not in methods:
            continue
        graph = record["block_flow"]
        counts[graph["status"]] += 1
        if graph["status"] == "unknown":
            reasons[graph["limitation"]["reason"]] += 1
            continue
        nodes = graph["nodes"]
        assert all(n["id"] == i for i, n in enumerate(nodes))
        assert all(0 <= e["from"] < len(nodes) and 0 <= e["to"] < len(nodes) for e in graph["edges"])
        origins = {(d["node"], d["binding"]) for d in graph["definitions"]}
        for read in graph["reads"]:
            assert read["sources"], (symbol, read)
            assert all((src["node"], read["binding"]) in origins for src in read["sources"])
        for t in graph["transfers"]:
            assert all((node, t["binding"]) in origins
                       for stage in ("first", "repeat", "after") for node in t[stage])
        counts["with_transfers"] += bool(graph["transfers"])
        selectors.update(loop["selector"] for loop in graph["loops"])

assert counts["modeled"] + counts["unknown"] == len(methods)
print(json.dumps(dict(snapshot=snapshot, definitions_with_closures=len(methods),
                      counts=counts, reasons=reasons, modeled_loops=selectors),
                 indent=2, sort_keys=True))
