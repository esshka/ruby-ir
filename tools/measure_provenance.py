"""Check the symbolic DAG and loop references on every closure in a v2 snapshot."""
import argparse
from collections import Counter
import json
from pathlib import Path
import sqlite3
import subprocess


def check(report):
    values = report["values"]

    def ids(items, limit=len(values)):
        assert all(type(i) is int and 0 <= i < limit for i in items), items

    for i, term in enumerate(values):
        for field in ("left", "right", "receiver", "input", "value"):
            if term.get(field) is not None:
                ids([term[field]], i)
        for field in ("args", "items", "guards"):
            ids(term.get(field, []), i)
        for arm in term.get("arms", []):
            ids([arm["guard"], arm["value"]], i)
    for event in report["events"]:
        ids([event["value"], event["guard"]])
    for loop in report["loops"]:
        slots = loop["slots"]
        for slot in slots:
            ids([slot["initial"], slot["current"], slot["after"]])
            assert values[slot["current"]]["kind"] == "current"
            if slot["next"] is not None:
                ids([slot["next"]])
        previous = [slot["initial"] for slot in slots]
        for step in loop["preview"]:
            assert previous == step["inputs"]
            previous = step["next"]
            if previous is not None:
                ids(previous)
        for state in [loop, *loop["preview"]]:
            for outcome in state["outcomes"]:
                assert len(outcome["values"]) == len(slots)
                ids([outcome["guard"], *outcome["values"]])


def main():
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
    counts, reasons = Counter(), Counter()
    for symbol in sorted(set(methods.values())):
        out = json.loads(subprocess.check_output(
            [args.binary, "--db", args.db, "provenance", symbol, "--iterations", "2"]))
        assert out["snapshot"] == snapshot
        for record in out["data"]["definitions"]:
            if record["key"] not in methods:
                continue
            report = record["provenance"]
            counts[report["status"]] += 1
            if report["status"] == "unknown":
                reasons[report["limitation"]["reason"]] += 1
                continue
            check(report)
            counts["with_carried_writes"] += any(loop["slots"] for loop in report["loops"])
            counts["two_step_previews"] += sum(len(loop["preview"]) == 2 for loop in report["loops"])
    assert counts["modeled"] + counts["unknown"] == len(methods)
    print(json.dumps(dict(snapshot=snapshot, definitions_with_closures=len(methods),
                          counts=counts, reasons=reasons), indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
