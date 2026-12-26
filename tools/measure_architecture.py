"""Inventory recognized extraction regions for methods with a captured assignment."""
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

matches = []
skipped = Counter()
for symbol in sorted(set(methods.values())):
    out = json.loads(subprocess.check_output([args.binary, "--db", args.db, "architecture", symbol]))
    assert out["snapshot"] == snapshot
    for hit in out["data"]["definitions"]:
        if hit["key"] not in methods:
            continue
        architecture = hit["architecture"]
        if architecture["extraction_limitation"]:
            skipped[architecture["extraction_limitation"]] += 1
        else:
            matches.append(dict(symbol=symbol, key=hit["key"],
                                lines=[v["span"]["line"] for v in architecture["regions"]]))
assert len(matches) + sum(skipped.values()) == len(methods)
print(json.dumps(dict(snapshot=snapshot, definitions_with_captured_write=len(methods),
                      matches=matches, skipped=skipped), indent=2, sort_keys=True))
