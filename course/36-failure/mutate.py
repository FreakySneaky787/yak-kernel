#!/usr/bin/env python3
"""mutate.py LIST.json [ID ...] - breaks one line of the kernel at a time and sees whether any test notices (chapter 36).

LIST.json is a list of mutations, each {"id": "...", "file": "kernel/src/x.rs", "old": "text that occurs exactly once", "new": "its replacement",
"why": "what a test should have noticed"}. For each mutation the script
  1. checks that `old` occurs exactly once in `file` (a mutation that does not apply is an error in the list, not a result),
  2. replaces it, runs `cargo test` in kernel/ (the real test suite, in QEMU) with a time limit,
  3. puts the file back - always, also after an error or Ctrl+C - and touches it, so that cargo sees a change,
  4. says what happened:
       RED    a test failed (the first one is named; the harness stops at the first), or a test hung (HANG): the mutation was *killed*
       BUILD  the changed code does not compile: the mutation is invalid and does not count
       GREEN  every test passed: the mutation *survived* - no test looks at that line (or the change makes no difference)
and writes build/mutation-report.json. The score is killed / (killed + survived).

Only for a working copy you can lose: it changes your sources while it runs (and puts them back). Do not edit them meanwhile, and do not run two copies.
"""
import json, os, re, shutil, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
LIMIT = int(os.environ.get("MUTATE_TIMEOUT", "400"))  # seconds for one `cargo test`; the harness's own limit is 180


def run_tests():
    started = time.time()
    try:
        r = subprocess.run("source $HOME/.cargo/env 2>/dev/null; cd kernel && cargo test", shell=True, executable="/bin/bash", cwd=HERE,
                           capture_output=True, text=True, timeout=LIMIT)
        out, code = r.stdout + r.stderr, r.returncode
    except subprocess.TimeoutExpired as e:
        out, code = (e.stdout or b"").decode(errors="replace") + (e.stderr or b"").decode(errors="replace"), 124
    return out, code, time.time() - started


def verdict(out, code):
    if "All tests passed" in out and code == 0:
        return "GREEN", ""
    if re.search(r"^error(\[E\d+\])?:", out, re.M) and "could not compile" in out:
        first = re.search(r"^error(\[E\d+\])?: .*", out, re.M)
        return "BUILD", first.group(0)[:120] if first else ""
    if "timeout after" in out or code == 124:
        last = [l for l in out.splitlines() if " ... " in l][-1:]
        return "HANG", (last[0].split(" ... ")[0] if last else "")[:120]
    # the name of the test that was running is the last "name ... " that comes before the panic (a test may print a lot after its name)
    why = re.search(r"^Error: panicked at (.*)\n(.*)", out, re.M)
    before = out[: why.start()] if why else out
    names = re.findall(r"^(\S+::\S+) \.\.\. ", before, re.M)
    name = names[-1] if names else "?"
    return "RED", name + (" - " + why.group(2)[:100] if why else "")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    mutations = json.load(open(sys.argv[1], encoding="utf-8"))
    only = set(sys.argv[2:])
    for path in (m["file"] for m in mutations):
        if os.path.exists(os.path.join(HERE, path + ".orig")):
            sys.exit(f"{path}.orig exists: an earlier run did not finish - put the file back by hand first")
    report = []
    for m in mutations:
        if only and m["id"] not in only:
            continue
        path = os.path.join(HERE, m["file"])
        source = open(path, encoding="utf-8").read()
        if source.count(m["old"]) != 1:
            sys.exit(f"{m['id']}: `old` occurs {source.count(m['old'])} times in {m['file']}, not once")
        shutil.copy(path, path + ".orig")
        try:
            open(path, "w", encoding="utf-8").write(source.replace(m["old"], m["new"]))
            out, code, seconds = run_tests()
        finally:
            shutil.move(path + ".orig", path)
            os.utime(path)
        kind, detail = verdict(out, code)
        report.append({"id": m["id"], "file": m["file"], "result": kind, "detail": detail, "why": m.get("why", ""), "seconds": round(seconds)})
        print(f"{m['id']:>4} {kind:5} {detail}  [{round(seconds)} s]", flush=True)
    killed = sum(r["result"] in ("RED", "HANG") for r in report)
    survived = sum(r["result"] == "GREEN" for r in report)
    invalid = sum(r["result"] == "BUILD" for r in report)
    os.makedirs(os.path.join(HERE, "build"), exist_ok=True)
    json.dump(report, open(os.path.join(HERE, "build", "mutation-report.json"), "w"), indent=1)
    print(f"killed {killed}, survived {survived}, invalid {invalid}" + (f", score {killed / (killed + survived):.0%}" if killed + survived else ""))


if __name__ == "__main__":
    main()
