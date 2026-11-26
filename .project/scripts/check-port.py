#!/usr/bin/env python3
"""Checks Last order's port into Studio (0.15, milestone 9, M9.2), against the real project and on a scratch copy.

    python3 .project/scripts/check-port.py [--substitution <scratch folder on disk>] [--outline <scratch folder on disk>]
                                           [--inventory [<file.json>]]

It reads LAST_ORDER and SPUMCAKE_SKILLS_SCRIPTS from the environment, or from the machine's `spumcake-local.env`
in this repository's folder or any folder above it, as check.sh does.

1. Since the commit before the port, Last order changed only as milestone 9 names: `working/` moved to `agent/`
   with no file's content changed, the scene files and their `records.jsonl` added, and the living pipeline's
   run log started. `.spumcake/` and `work/` are left out, as M9.2 says.
2. `request.py check` passes.
3. With `--substitution`, the harness half of the substitution test: a copy with `.spumcake/` deleted, where
   Spumcake-Skills alone makes the living pipeline's next take against a stand-in, spending nothing. No tracked
   file changes but the run log, which only gains lines, and `request.py check` still passes.

4. With `--outline`, the Skills half of an outline's two answers, on a copy, against Last order's real canon: the one
   item `touches` lists as out of date, "Otis: line keyframe, the line", is outlined; Ignore, which Studio files
   as `pipeline.py keep` with the reason "Ignored in Studio", clears it; and, on the copy put back as it was,
   fixing the dependency chain does too: a take of its step made against a stand-in and published with
   `--fixes`, which the run log names as fixing the version it replaces.
5. With `--inventory`, what Studio should show of Last order under the data model guide and the 0.15 plan's rule
   "How publishing maps onto Skills", worked out from the project's own files: each chain of the living
   pipeline as a recipe and each step as a cell, with the asset in use, its iterations, and its gallery's
   rounds; the canon with no step, as finishing under the asset it was made from or as a reference asset
   outside any cell; what `touches` outlines and what is unverified; and where every report shows. Slices 3
   and 4 compare the real screen with it. Given a file, it also writes the inventory there as JSON.

It spends nothing and changes nothing in Last order.
"""
import json
import os
import re
import shutil
import subprocess
import sys

# The last commit to Last order before the port began: its README, 2026-11-15.
BASE = "66b7acd"
# What the port adds, relative to the project, beside `agent/`.
ADDED = [
    re.compile(r"prompts/resources/\d{4}-\d\d-\d\d_\d\d-\d\d-diner-scene-[\w-]+\.glb"),
    re.compile(r"prompts/resources/records\.jsonl"),
    re.compile(r"pipeline/002/runs\.jsonl"),
]


def settings():
    found = {k: os.environ[k] for k in ("LAST_ORDER", "SPUMCAKE_SKILLS_SCRIPTS") if os.environ.get(k)}
    d = os.path.abspath(os.path.dirname(__file__))
    while d != "/":
        f = os.path.join(d, "spumcake-local.env")
        if os.path.isfile(f):
            for line in open(f):
                if "=" in line and not line.lstrip().startswith("#"):
                    name, value = line.strip().split("=", 1)
                    found.setdefault(name, value)
            break
        d = os.path.dirname(d)
    missing = [k for k in ("LAST_ORDER", "SPUMCAKE_SKILLS_SCRIPTS") if not os.path.isdir(found.get(k, ""))]
    if missing:
        sys.exit("check-port: set " + " and ".join(missing) + ", or name them in spumcake-local.env")
    return found["LAST_ORDER"], found["SPUMCAKE_SKILLS_SCRIPTS"]


def run(args, cwd):
    return subprocess.run(args, cwd=cwd, capture_output=True, text=True)


def changed_since_base(project):
    """Every change to the project since BASE, committed or not, leaving out .spumcake/ and work/."""
    top = run(["git", "rev-parse", "--show-toplevel"], project).stdout.strip()
    prefix = os.path.relpath(project, top) + "/"
    lines = run(["git", "diff", "--name-status", "-M100%", BASE, "--", project], top).stdout.splitlines()
    lines += ["?\t" + p for p in run(["git", "ls-files", "--others", "--exclude-standard", "--", project], top).stdout.splitlines()]
    problems, moved, added = [], 0, 0
    for line in lines:
        status, *paths = line.split("\t")
        paths = [p[len(prefix):] if p.startswith(prefix) else p for p in paths]
        if paths[-1].startswith((".spumcake/", "work/")):
            continue
        if status == "R100" and paths[0].startswith("working/") and paths[1] == "agent/" + paths[0][len("working/"):]:
            moved += 1
        elif status in ("A", "?") and any(r.fullmatch(paths[-1]) for r in ADDED):
            added += 1
        else:
            problems.append("not a change the port names: %s %s" % (status, " -> ".join(paths)))
    return moved, added, problems


def check(scripts, project):
    r = run([sys.executable, os.path.join(scripts, "request.py"), "check"], project)
    return r.returncode == 0 and " 0 problems" in r.stdout, (r.stdout + r.stderr).strip().splitlines()[-1:]


def substitution(scripts, project, scratch):
    copy = os.path.join(os.path.abspath(scratch), "last-order")
    if os.path.exists(copy):
        shutil.rmtree(copy)
    shutil.copytree(project, copy, symlinks=True)
    shutil.rmtree(os.path.join(copy, ".spumcake"), ignore_errors=True)
    for args in (["git", "init", "-q"], ["git", "add", "-A"],
                 ["git", "-c", "user.name=check", "-c", "user.email=check@localhost", "commit", "-qm", "before"]):
        if run(args, copy).returncode:
            return ["could not make a git baseline of the copy: " + " ".join(args)]
    pipeline = [sys.executable, os.path.join(scripts, "pipeline.py")]
    plan = run(pipeline + ["rerun", "002", "--stand-in", "--plan"], copy)
    found = re.search(r"Plan hash: (\w+)", plan.stdout)
    if not found:
        return ["the harness found no next step: " + (plan.stdout + plan.stderr).strip()[-300:]]
    take = run(pipeline + ["rerun", "002", "--stand-in", "--expect", found.group(1)], copy)
    if take.returncode or "take: " not in take.stdout:
        return ["the harness made no take: " + (take.stdout + take.stderr).strip()[-300:]]
    problems = []
    for line in run(["git", "status", "--porcelain"], copy).stdout.splitlines():
        status, path = line[:2], line[3:]
        if status == "??":
            continue
        if path != "pipeline/002/runs.jsonl":
            problems.append("the harness changed a tracked file: " + path)
            continue
        removed = [l for l in run(["git", "diff", "--", path], copy).stdout.splitlines() if l.startswith("-") and not l.startswith("---")]
        if removed:
            problems.append("the run log lost lines")
    ok, last = check(scripts, copy)
    if not ok:
        problems.append("request.py check on the copy: " + " ".join(last))
    shutil.rmtree(copy)
    return problems


OUTLINED = "Otis: line keyframe, the line"
IGNORED = "Ignored in Studio"


def outline(scripts, project, scratch):
    """Ignore and fixing the dependency chain, each clearing Last order's one outline, on a copy."""
    copy = os.path.join(os.path.abspath(scratch), "last-order")
    if os.path.exists(copy):
        shutil.rmtree(copy)
    shutil.copytree(project, copy, symlinks=True)
    for args in (["git", "init", "-q"], ["git", "add", "-A"],
                 ["git", "-c", "user.name=check", "-c", "user.email=check@localhost", "commit", "-qm", "before"]):
        if run(args, copy).returncode:
            return ["could not make a git baseline of the copy: " + " ".join(args)]
    pipeline = [sys.executable, os.path.join(scripts, "pipeline.py")]

    def out_of_date():
        r = run(pipeline + ["touches", "002", "--json"], copy)
        return {item["artifact"] for item in json.loads(r.stdout).get("out_of_date", [])}

    problems = []
    if out_of_date() != {OUTLINED}:
        problems.append("touches does not list exactly %r: %s" % (OUTLINED, sorted(out_of_date())))
    # Ignore: what Studio files, and nothing else.
    keep = run(pipeline + ["keep", "002", OUTLINED, "--reason", IGNORED], copy)
    if keep.returncode:
        problems.append("keep refused Ignore: " + (keep.stdout + keep.stderr).strip()[-300:])
    elif OUTLINED in out_of_date():
        problems.append("Ignore did not clear the outline")
    changed = [line[3:] for line in run(["git", "status", "--porcelain"], copy).stdout.splitlines() if not line.startswith("??")]
    if changed != ["pipeline/002/runs.jsonl"]:
        problems.append("Ignore changed more than the run log: %s" % changed)
    # Put the copy back as it was, then fix the dependency chain instead.
    run(["git", "checkout", "-q", "--", "."], copy)
    run(["git", "clean", "-qfd"], copy)
    chain, step = "the line-art shot", "line keyframe, the line"
    plan = run(pipeline + ["rerun", "002", "--step", chain, step, "--stand-in", "--plan"], copy)
    found = re.search(r"Plan hash: (\w+)", plan.stdout)
    take = run(pipeline + ["rerun", "002", "--step", chain, step, "--stand-in", "--expect", found.group(1)], copy) if found else plan
    files = re.findall(r"^take: (\S+)", take.stdout, re.M)
    report = re.search(r"^report: requests/(\S+)\.html", take.stdout, re.M)
    if not files or not report:
        problems.append("the fix made no take: " + (take.stdout + take.stderr).strip()[-300:])
    else:
        publish = run(pipeline + ["publish", "002", OUTLINED, "--file", files[0], "--request", report.group(1),
                                  "--chain", chain, "--fixes"], copy)
        if publish.returncode:
            problems.append("publish --fixes refused the fix: " + (publish.stdout + publish.stderr).strip()[-400:])
        elif OUTLINED in out_of_date():
            problems.append("the fix did not clear the outline")
        events = [json.loads(line) for line in open(os.path.join(copy, "pipeline/002/runs.jsonl")) if line.strip()]
        if not any(e.get("event") == "publish" and e.get("artifact") == OUTLINED and e.get("fixes") for e in events):
            problems.append("the run log does not name the publish as a fix")
        ok, last = check(scripts, copy)
        if not ok:
            problems.append("request.py check after the fix: " + " ".join(last))
    shutil.rmtree(copy)
    return problems


def records(project):
    """Each report's record in requests/, by its id, and the request that made each file named as an output."""
    found, made = {}, {}
    for name in sorted(os.listdir(os.path.join(project, "requests"))):
        if not name.endswith(".html"):
            continue
        text = open(os.path.join(project, "requests", name), errors="replace").read()
        m = re.search(r'<script type="application/json" id="request">(.*?)</script>', text, re.S)
        record = {}
        if m:
            try:
                record = json.loads(m.group(1))
            except ValueError:
                pass
        found[name[:-5]] = record
        for out in record.get("outputs") or []:
            made[out] = name[:-5]
    return found, made


def inventory(scripts, project):
    """What Studio should show of Last order, from its own files."""
    def sql(query):
        r = run([sys.executable, os.path.join(scripts, "pipeline.py"), "sql", "002", query, "--read-only"], project)
        return [line.split(" | ") for line in r.stdout.splitlines() if line.strip()]
    found, made = records(project)
    chains = [row[0] for row in sql("SELECT name FROM chain ORDER BY ord")]
    steps = sql("SELECT chain, name, COALESCE(artifact, '') FROM step ORDER BY chain, ord")
    artifacts = {row[0]: {"file": row[1], "request": row[2] if len(row) > 2 else ""}
                 for row in sql("SELECT id, file, COALESCE(request, '') FROM artifact")}
    made_from = {}
    for row in sql("SELECT artifact, source, role FROM made_from"):
        made_from.setdefault(row[0], []).append((row[1], row[2] if len(row) > 2 else ""))
    touches = json.loads(run([sys.executable, os.path.join(scripts, "pipeline.py"), "touches", "002", "--json"], project).stdout)
    outlined = {item["artifact"] for item in touches.get("out_of_date", [])}
    unverified = {item["artifact"] for item in touches.get("unverified", [])}

    cells, shown = [], {}
    for chain, step, artifact in steps:
        rounds = sorted(rid for rid, r in found.items() if (r.get("chain"), r.get("step")) == (chain, step))
        canon = artifacts.get(artifact, {})
        made_by = canon.get("request") or made.get(canon.get("file", ""), "")
        if made_by and made_by not in rounds and made_by in found:
            rounds.append(made_by)
        for rid in rounds:
            shown.setdefault(rid, "a cell's gallery: %s / %s" % (chain, step))
        cells.append({"chain": chain, "step": step, "artifact": artifact, "in_use": canon.get("file"),
                      # Rule (a): a version is an iteration only when its record names the artifact in --from;
                      # Last order's published versions predate edited_from, so each asset in use is one iteration.
                      "iterations": 1 if canon.get("file") else 0, "rounds": len(rounds),
                      "outlined": artifact in outlined, "unverified": artifact in unverified})
    in_cells = {c["artifact"] for c in cells}
    finishing, outside = [], []
    for aid, a in sorted(artifacts.items()):
        if aid in in_cells:
            continue
        # Rule (b): finishing carries an asset's own picture, retimed, upscaled, or mixed, as Last order's
        # records name it ("the picture, untouched", "the 60 fps picture, upscaled"); a chain of finishing
        # belongs to the asset at its root. Anything else made from canon, with no step, is rule (c)'s.
        root, seen = aid, set()
        while root not in in_cells and root not in seen:
            seen.add(root)
            picture = [src for src, role in made_from.get(root, []) if re.search(r"\bpicture\b", role)]
            if not picture:
                break
            root = picture[0]
        if root in in_cells and root != aid:
            finishing.append({"artifact": aid, "file": a["file"], "under": root})
        else:
            # Rule (c): canon with no step is a reference asset outside any cell.
            outside.append({"artifact": aid, "file": a["file"]})
        if made.get(a["file"]):
            shown.setdefault(made[a["file"]], "canon outside a cell: " + aid)
    for rid in found:
        shown.setdefault(rid, "the project panel and its report only")
    where = {}
    for place in shown.values():
        key = place.split(":")[0]
        where[key] = where.get(key, 0) + 1
    # The grouping before 2026-11-20: every image, video, or sound a report in requests/ made, and published canon
    # no report made. The project panel's Library is now "library_by_rule" below.
    media = (".png", ".jpg", ".jpeg", ".webp", ".mp4", ".mov", ".webm", ".wav", ".mp3", ".m4a", ".flac", ".ogg")
    outputs = {out for r in found.values() for out in r.get("outputs") or [] if out.lower().endswith(media)}
    canon_media = {a["file"] for a in artifacts.values() if a["file"].lower().endswith(media)}
    assets = {"made_by_reports": len(outputs), "canon_no_report": len(canon_media - outputs), "all": len(outputs | canon_media)}
    # What the project holds, read apart from Studio's own grouping, so the screen and this count never agree by
    # reading the same partial source: every report as Skills lists them (`requests/` and `sources/`), and every
    # media file in the folders a request or the pre-vis files into, with those the Library above leaves out named.
    listed = run([sys.executable, os.path.join(scripts, "request.py"), "list"], project).stdout.split("\n")
    skills_reports = [line.split()[0] for line in listed if line.strip()]
    held = set()
    for folder in ("library", "prompts/resources", "sources"):
        for root, _dirs, files in os.walk(os.path.join(project, folder)):
            for f in files:
                if f.lower().endswith(media):
                    held.add(os.path.relpath(os.path.join(root, f), project))
    # Library by the plan's rule of 2026-11-20: every image, video, or sound a report or the project's records name
    # is an asset, `sources/` included; a file nothing records is left out as stray. A report names a file as an
    # output or as a reference sent, and both count, as the Studio session manager settled the same day.
    def named(value, within=False):
        """The media files a value names. With `within`, also a path inside a longer string, such as an export
        command a record keeps (`--reference far-end-wall=prompts/resources/...door-swing.mp4`)."""
        if isinstance(value, str):
            found = {value} if value.lower().endswith(media) else set()
            if within:
                found |= {m for m in re.findall(r"[\w./-]+", value) if m.lower().endswith(media)}
            return found
        if isinstance(value, dict):
            value = list(value.values())
        return set().union(*(named(v, within) for v in value)) if isinstance(value, list) else set()
    every_output, referenced = set(), set()
    for folder in ("requests", "sources"):
        d = os.path.join(project, folder)
        for name in sorted(os.listdir(d)) if os.path.isdir(d) else []:
            m = re.search(r'<script type="application/json" id="request">(.*?)</script>',
                          open(os.path.join(d, name), errors="replace").read(), re.S) if name.endswith(".html") else None
            if m:
                record = json.loads(m.group(1).replace("<\\/", "</"))
                every_output |= named(record.get("outputs"))
                referenced |= named(record.get("references"))
    recorded = set()
    for root, _dirs, files in os.walk(project):
        if "records.jsonl" in files and os.path.relpath(root, project).split(os.sep)[0] not in ("agent", ".git", "work", ".spumcake"):
            for line in open(os.path.join(root, "records.jsonl")):
                if line.strip():
                    recorded |= named(json.loads(line), within=True)
    # And the project's build scripts, which the owner counted on 2026-11-20 for the delivered film's soundtrack,
    # named only by the mix scripts that muxed it. They are the scripts filed in prompts/resources/, beside what they
    # build; agent/'s are the agent's working scripts, which name drafts the owner left out by name.
    scripted = set()
    resources = os.path.join(project, "prompts", "resources")
    for name in sorted(os.listdir(resources)) if os.path.isdir(resources) else []:
        if name.endswith((".sh", ".py")):
            scripted |= named(open(os.path.join(resources, name), errors="replace").read(), within=True)
    recorded |= scripted
    library = (every_output | referenced | recorded | canon_media) & held | canon_media
    held_by = {"skills_reports": len(skills_reports),
               "reports_outside_requests": sorted(set(skills_reports) - set(found)),
               "media_held": len(held), "media_without_a_place": sorted(held - (outputs | canon_media)),
               "library_by_rule": len(library),
               "named_only_as_a_reference": sorted((held & referenced) - every_output - recorded - canon_media),
               "stray": sorted(held - library)}
    return {"recipes": chains, "cells": cells, "finishing": finishing, "outside_cells": outside, "assets": assets,
            "outlined": sorted(outlined), "unverified": sorted(unverified), "reports": len(found), "reports_shown": where,
            "held": held_by}


def summary(inv):
    cells = inv["cells"]
    print("inventory: %d recipes, %d cells (%d with an asset in use, %d without), %d iterations in all"
          % (len(inv["recipes"]), len(cells), sum(1 for c in cells if c["in_use"]), sum(1 for c in cells if not c["in_use"]),
             sum(c["iterations"] for c in cells)))
    print("  rounds in cells' galleries: %d; cells with more than one round: %d"
          % (sum(c["rounds"] for c in cells), sum(1 for c in cells if c["rounds"] > 1)))
    print("  finishing under a cell's asset: %d (%s)" % (len(inv["finishing"]), ", ".join(f["artifact"] for f in inv["finishing"])))
    print("  canon outside any cell: %d (%s)" % (len(inv["outside_cells"]), ", ".join(o["artifact"] for o in inv["outside_cells"])))
    print("  outlined in red: %d (%s); unverified: %d" % (len(inv["outlined"]), ", ".join(inv["outlined"]), len(inv["unverified"])))
    print("  assets by the grouping before 2026-11-20, requests/ and canon only: %(all)d (%(made_by_reports)d made by reports, %(canon_no_report)d canon no report made)" % inv["assets"])
    print("  reports: %d, shown in %s" % (inv["reports"], "; ".join("%s %d" % (k, v) for k, v in sorted(inv["reports_shown"].items()))))
    held = inv["held"]
    print("what the project holds, read apart from Studio's grouping:")
    print("  reports Skills lists: %d; outside requests/, so in none of the counts above: %d"
          % (held["skills_reports"], len(held["reports_outside_requests"])))
    print("  media in library/, prompts/resources/, and sources/: %d; in no asset above: %d"
          % (held["media_held"], len(held["media_without_a_place"])))
    by_folder = {}
    for path in held["media_without_a_place"]:
        top = "prompts/resources" if path.startswith("prompts/resources/") else path.split("/")[0]
        by_folder[top] = by_folder.get(top, 0) + 1
    print("    by folder: " + "; ".join("%s %d" % kv for kv in sorted(by_folder.items())))
    print("  Library by the rule of 2026-11-20 (a report's outputs and references sent, records.jsonl, build scripts, canon): %d assets,"
          " %d of them named only as a reference sent; stray, which nothing records: %d"
          % (held["library_by_rule"], len(held["named_only_as_a_reference"]), len(held["stray"])))


def main():
    project, scripts = settings()
    if "--inventory" in sys.argv:
        inv = inventory(scripts, project)
        summary(inv)
        k = sys.argv.index("--inventory")
        if k + 1 < len(sys.argv) and not sys.argv[k + 1].startswith("--"):
            with open(sys.argv[k + 1], "w") as fh:
                json.dump(inv, fh, indent=1, ensure_ascii=False)
            print("written to " + sys.argv[k + 1])
        return
    problems = []
    moved, added, found = changed_since_base(project)
    problems += found
    print("since %s: %d files moved from working/ to agent/, %d added as the port names" % (BASE, moved, added))
    ok, last = check(scripts, project)
    print("request.py check: " + " ".join(last))
    if not ok:
        problems.append("request.py check failed")
    if "--outline" in sys.argv:
        found = outline(scripts, project, sys.argv[sys.argv.index("--outline") + 1])
        print("outline, Ignore and fixing the dependency chain: " + ("passed" if not found else "failed"))
        problems += found
    if "--substitution" in sys.argv:
        scratch = sys.argv[sys.argv.index("--substitution") + 1]
        found = substitution(scripts, project, scratch)
        print("substitution, harness half: " + ("passed" if not found else "failed"))
        problems += found
    for p in problems:
        print("PROBLEM: " + p)
    print("The port's checks passed." if not problems else "The port's checks failed.")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
