#!/usr/bin/env python3
"""Check the playground-build eval's cases offline. No model, no network.

For every case under cases/ it runs `helmsman-plc test` (the box's own
requirement-test runner) on throwaway copies:

  oracle  reference/ plus hidden/ and the project's kept tests: must be green.
          A hidden test its own reference fails is a broken case.
  null    start/ plus hidden/: must be red, or not build. A hidden test
          the untouched file passes cannot tell a change from no change.
          Cases marked hidden_passes_on_start (behaviour must stay the
          same) must be green here instead.
  own     start/ with its own requirement tests: green, so a red one
          later is the answer's doing.
  broken  a case tagged fix must not build as it starts.

usage: python3 -I evals/playground-build/check.py [CASE_ID ...]
       python3 -I evals/playground-build/check.py --cases-md   (rewrite CASES.md)
       HELMSMAN_PLC=path/to/helmsman-plc overrides target/debug/helmsman-plc
exit status: 0 every check held, 1 at least one did not, 2 it could not run.
"""

import json
import os
import pathlib
import shutil
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parent.parent
WORK = REPO / "target" / "eval-check"
EXPECT = {"code", "rename", "no_code", "question", "any"}
GREEN, RED, BROKEN = 0, 1, 2


def run(plc, name, parts):
    """Exit status and output of `helmsman-plc test` on the files of `parts`."""
    d = WORK / name
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    for src, skip in parts:
        for f in sorted(src.iterdir()):
            if f.stem not in skip:
                shutil.copy(f, d / f.name)
    r = subprocess.run([plc, "test", str(d)], capture_output=True, text=True, timeout=120, check=False)
    return r.returncode, (r.stdout + r.stderr).strip()


def check(plc, case):
    """The problems of one case folder, as lines."""
    bad = []
    try:
        meta = json.loads((case / "case.json").read_text())
    except (OSError, ValueError) as e:
        return [f"case.json: {e}"]
    if meta.get("id") != case.name:
        bad.append("case.json: id is not the folder's name")
    if meta.get("expect") not in EXPECT:
        bad.append(f"case.json: expect must be one of {sorted(EXPECT)}")
    if not str(meta.get("instruction", "")).strip() or not meta.get("tags"):
        bad.append("case.json: instruction and tags are required")
    start, hidden, ref = case / "start", case / "hidden", case / "reference"
    scope = meta.get("scope", {})
    if (scope.get("kind") == "new") == start.is_dir():
        bad.append("case.json: scope new goes with no start/ folder, and only then")
    if scope.get("kind") == "lines":
        n = len((start / scope["file"]).read_text().splitlines())
        if not 1 <= scope["from"] <= scope["to"] <= n:
            bad.append("case.json: the selected lines are not in the file")
    if meta.get("expect") == "rename" and not meta.get("rename"):
        bad.append("case.json: expect rename needs the old and new name")
    if hidden.is_dir() != ref.is_dir():
        bad.append("hidden/ and reference/ come together")
    if meta.get("expect") == "code" and not hidden.is_dir():
        bad.append("a case that expects code needs hidden/ and reference/")
    if bad or not hidden.is_dir():
        return bad

    replaced = set(meta.get("replaces", []))
    kept = [(start, {"main"} | replaced)] if start.is_dir() else []
    code, out = run(plc, f"{case.name}/oracle", [(ref, set()), (hidden, set()), *kept])
    if code != GREEN:
        bad.append(f"oracle: the reference does not pass (exit {code})\n{out}")
    if start.is_dir():
        code, out = run(plc, f"{case.name}/null", [(start, set()), (hidden, set())])
        if meta.get("hidden_passes_on_start"):
            if code != GREEN:
                bad.append(f"null: the starting file should pass here (exit {code})\n{out}")
        elif code not in (RED, BROKEN):
            bad.append(f"null: the hidden tests pass on the untouched file (exit {code})\n{out}")
        code, out = run(plc, f"{case.name}/own", [(start, set())])
        if "fix" in meta["tags"]:
            if code != BROKEN:
                bad.append(f"broken: a fix case must not build as it starts (exit {code})\n{out}")
        elif code != GREEN:
            bad.append(f"own: the starting project is not green (exit {code})\n{out}")
    return bad


def fenced(text):
    """`text` in a fence longer than any run of backticks in it."""
    run_len, longest = 0, 0
    for ch in text:
        run_len = run_len + 1 if ch == "`" else 0
        longest = max(longest, run_len)
    fence = "`" * max(4, longest + 1)
    return f"{fence}\n{text.rstrip()}\n{fence}\n"


def requirement(test_file):
    """A requirement test's first comment: what it checks, in words."""
    first = test_file.read_text().splitlines()[0]
    return first.removeprefix("(*").removesuffix("*)").strip()


def cases_md(cases):
    """CASES.md: every case in full, for a person to read and sign off."""
    metas = [json.loads((c / "case.json").read_text()) for c in cases]
    out = [
        "# Playground build eval: the cases\n",
        "Written by `check.py --cases-md` from `cases/`; edit a case there, not here.\n",
        "| id | tags | expect | starts from | hidden tests |",
        "|---|---|---|---|---|",
    ]
    for case, m in zip(cases, metas):
        hidden = sorted((case / "hidden").glob("*.st")) if (case / "hidden").is_dir() else []
        scope = m["scope"]
        starts = "nothing (new project)" if scope["kind"] == "new" else f"`cases/{m['id']}/start/`"
        out.append(f"| {m['id']} | {', '.join(m['tags'])} | {m['expect']} | {starts} | {len(hidden)} |")
    for case, m in zip(cases, metas):
        scope = m["scope"]
        out.append(f"\n## {m['id']}\n")
        out.append(f"Tags: {', '.join(m['tags'])}. Expected: {m['expect']}.\n")
        out.append("Instruction:\n")
        out.append(fenced(m["instruction"]))
        if m.get("note"):
            out.append(m["note"] + "\n")
        if m.get("rename"):
            out.append(f"Right answer: `Offer: rename {m['rename']['old']} {m['rename']['new']}` and no code.\n")
        for e in m.get("earlier", []):
            out.append("Already carried out on this file (sent as an earlier instruction):\n")
            out.append(fenced(e))
        if scope["kind"] == "lines":
            out.append(f"Only lines {scope['from']} to {scope['to']} of {scope['file']} are selected and may change.\n")
        start = case / "start"
        for f in sorted(start.glob("*.st")) if start.is_dir() else []:
            what = "Starting file" if f.name == "main.st" else "Requirement test already in the project"
            out.append(f"{what}, `{f.name}`:\n")
            out.append(fenced(f.read_text()))
        hidden = sorted((case / "hidden").glob("*.st")) if (case / "hidden").is_dir() else []
        if hidden:
            out.append("Hidden tests (the model never sees them), in `hidden/`:\n")
            out.extend(f"- `{h.name}`: {requirement(h)}" for h in hidden)
            out.append(f"\nReference answer: `cases/{m['id']}/reference/main.st`.")
    return "\n".join(out) + "\n"


def main(argv):
    if argv == ["--cases-md"]:
        cases = sorted(p for p in (HERE / "cases").iterdir() if p.is_dir())
        (HERE / "CASES.md").write_text(cases_md(cases))
        print(f"wrote {HERE / 'CASES.md'} ({len(cases)} cases)")
        return 0
    plc = os.environ.get("HELMSMAN_PLC", str(REPO / "target" / "debug" / "helmsman-plc"))
    if not pathlib.Path(plc).is_file():
        print(f"error: {plc} is missing: cargo build --locked -p helmsman-plc", file=sys.stderr)
        return 2
    cases = sorted(p for p in (HERE / "cases").iterdir() if p.is_dir())
    if argv:
        cases = [c for c in cases if c.name in argv]
    failed = 0
    for case in cases:
        bad = check(plc, case)
        failed += bool(bad)
        print(f"{'FAIL' if bad else 'ok  '}  {case.name}")
        for b in bad:
            print("      " + b.replace("\n", "\n      "))
    print(f"{len(cases)} case(s), {failed} failed")
    return 1 if failed or not cases else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
