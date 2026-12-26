"""Recheck candidate membership evidence and graph boundaries on the captured-write slice."""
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
usage = Counter()
summary, forms, statuses, skipped = Counter(), Counter(), Counter(), Counter()


def check_candidate(d, candidate):
    members, states = set(candidate["members"]), set(candidate["states"])
    assert members and members == set(map(int, candidate["reasons"]))
    assert all(d["units"][u]["id"] == u and candidate["reasons"][str(u)] for u in members)
    internal, crossing = [], []
    for i, edge in enumerate(d["edges"]):
        source, target = edge["from"] in members, edge["to"] in members
        if source and target:
            internal.append(i)
        if source != target:
            crossing.append(i)
    links = candidate["links"]
    assert internal == links["internal"] and crossing == links["crossing"]
    assert Counter(d["edges"][i]["kind"] for i in crossing) == links["by_kind"]
    assert sum(d["edges"][i]["kind"] == "loop_carried" for i in internal) == links["internal_repeats"]
    assert candidate["contains"] == [c["id"] for c in d["candidates"] if
                                     set(c["members"]) < members and set(c["states"]) <= states]
    assert states == {access["binding"] for access in candidate["access"]}
    for access in candidate["access"]:
        assert access["readers"] == sorted(u for u in members if access["binding"] in d["units"][u]["inputs"])
    for evidence in candidate["contracts"]:
        contract = d["state_contracts"][evidence["contract"]]
        assert evidence["conditional_laws"] == [law["law"] for law in contract["candidates"]]
        assert all(role["unit"] in members for role in evidence["inside"])
        assert all(role["unit"] not in members for role in evidence["outside"])
    if candidate["kind"] == "process":
        assert any(d["units"][u]["kind"] == "iteration" for u in members)
    if candidate["kind"] == "calculation":
        assert d["boundaries"][candidate["boundary"]]["unit"] in members
    boundary = candidate["state_boundary"]
    usage[boundary["usage"]] += 1
    for read in boundary["observations"]:
        if read["after_contract"] is not None:
            contract = d["state_contracts"][read["after_contract"]]
            assert contract["after"] == read["value"] and contract["binding"] == read["binding"]
    if boundary["usage"] == "after_loop_only":
        assert boundary["after_only_readers"] == boundary["external_readers"]
        assert all(read["after_contract"] is not None for read in boundary["observations"])
    forms[candidate["kind"]] += 1
    statuses[candidate["simulation"]["status"]] += 1
    summary["multi_state"] += len(states) > 1
    summary["open_state_boundary"] += not candidate["state_boundary"]["closed"]
    summary["with_conditional_laws"] += any(e["conditional_laws"] for e in candidate["contracts"])


for symbol in sorted(set(methods.values())):
    out = json.loads(subprocess.check_output([args.binary, "--db", args.db, "abstractions", symbol]))
    assert out["snapshot"] == snapshot
    for hit in out["data"]["definitions"]:
        key = hit["key"]
        if key not in methods:
            continue
        assert key not in seen and methods[key] == symbol
        seen.add(key)
        d = hit["abstractions"]
        if d["status"] != "modeled":
            skipped[d["limitation"]["reason"]] += 1
            assert not d["candidates"]
            continue
        summary["modeled"] += 1
        summary["definitions_with_groups"] += bool(d["candidates"])
        for i, c in enumerate(d["candidates"]):
            assert c["id"] == i
            check_candidate(d, c)
assert seen == set(methods)
print(json.dumps(dict(snapshot=snapshot, definitions_with_captured_write=len(seen), summary=summary,
                      forms=forms, state_usage=usage, simulation=statuses, skipped=skipped), indent=2, sort_keys=True))
