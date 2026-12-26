"""Inventory v2 syntax facts. Optionally compare a v1 database of identical sources."""
import argparse
import json
import sqlite3
from collections import Counter
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("db", type=Path)
parser.add_argument("--previous", type=Path)
args = parser.parse_args()


def uri(path):
    return path.resolve().as_uri() + "?mode=ro"


def inventory(db):
    counts = Counter()
    for row, in db.execute("SELECT payload FROM methods"):
        method = json.loads(row)
        arena = method["arena"]
        counts["methods"] += 1
        counts["bindings"] += len(arena["bindings"])
        counts["expressions"] += len(arena["exprs"])
        counts["with_opaque"] += method["limitation"] is not None
        counts["with_closure"] += len(arena["scopes"]) > 1
        for scope in arena["scopes"][1:]:
            counts[scope["kind"] + "_scopes"] += 1
        captured = set()
        for expr in arena["exprs"]:
            op = expr["op"]
            if op.get("depth", 0):
                captured.add(op["binding"])
                counts["captured_uses"] += 1
                counts["captured_writes"] += op["kind"] in ("write", "target")
        counts["captured_bindings"] += len(captured)
    return dict(counts)


def compare(db, previous):
    db.execute("ATTACH DATABASE ? AS prev", (uri(previous),))
    version, snapshot = db.execute("SELECT ir_version, snapshot FROM prev.meta").fetchone()
    if version != 1:
        raise ValueError("expected v1 baseline")
    for a, b in (("main", "prev"), ("prev", "main")):
        if db.execute(f"""SELECT path,sha256 FROM {a}.files
                          EXCEPT SELECT path,sha256 FROM {b}.files""").fetchone():
            raise ValueError("source manifests differ")
    same, now_complete = db.execute("""
        SELECT count(*),sum(old.limitation='block_node' AND new.limitation IS NULL)
        FROM prev.methods old JOIN main.methods new USING(path, start_byte, symbol)
    """).fetchone()
    return dict(snapshot=snapshot, identical_definitions=same,
                old_block_limitation_now_without_opaque=now_complete,
                old_limited=db.execute("SELECT count(*) FROM prev.methods WHERE limitation IS NOT NULL").fetchone()[0],
                old_calls=db.execute("SELECT count(*) FROM prev.calls").fetchone()[0])


with sqlite3.connect(uri(args.db), uri=True) as conn:
    conn.execute("BEGIN")
    version, snapshot = conn.execute("SELECT ir_version,snapshot FROM meta").fetchone()
    if version != 2:
        raise ValueError("expected v2 index")
    result = dict(snapshot=snapshot, syntax=inventory(conn))
    if args.previous:
        result["previous"] = compare(conn, args.previous)
    print(json.dumps(result, indent=2))
