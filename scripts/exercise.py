#!/usr/bin/env python3
"""The exercises of the course (docs/exercises.md, exercises/exercises.json).

An exercise is a function of a chapter whose body you write again. The chapter's own tests are the check: `stub` replaces the body by `todo!("exercise: ...")`,
`make test` in the chapter folder goes red, and it is green again when your body is right. The chapter's original code is the solution - look at it only after you tried.

  scripts/exercise.py list
  scripts/exercise.py stub DIR ID        replace the body of the function of exercise ID in the chapter folder DIR (a copy of course/NN-slug!)
  scripts/exercise.py check [ID ...]     prove for each exercise, in a temporary copy: with the stub the tests are red because of the stub,
                                         with the original body they are green (builds the chapter twice: minutes per exercise)
  scripts/exercise.py wrong [ID ...]     try the wrong versions of exercises/wrong.json (a chapter copy at a time): red = the tests catch it, GREEN = they do not
  scripts/exercise.py static             only: the exercise list, the files and functions, docs/exercises.md (part of `make docs-check`)
  scripts/exercise.py --selftest

`check` needs the Limine files (`make limine`) and the toolchain of the course; it does not touch the chapter folder in the repository.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
MARK = "exercise:"


def load():
    return json.load(open(os.path.join(ROOT, "exercises", "exercises.json"), encoding="utf-8"))


def skip_string_or_comment(text, i):
    """If a string, char literal or comment starts at text[i], the index after it; else i."""
    if text.startswith("//", i):
        j = text.find("\n", i)
        return len(text) if j < 0 else j
    if text.startswith("/*", i):
        j = text.find("*/", i + 2)
        return len(text) if j < 0 else j + 2
    if text[i] == '"':
        j = i + 1
        while j < len(text) and text[j] != '"':
            j += 2 if text[j] == "\\" else 1
        return j + 1
    if text[i] == "'":
        m = re.match(r"'(\\.[^']*|[^\\'])'", text[i:])
        if m:
            return i + m.end()
    return i


def body_span(text, name):
    """(start, end) of the `{ ... }` of the function `name` (the only `fn name(` in the text), or an error."""
    found = list(re.finditer(r"^[ \t]*(?:pub(?:\([a-z]+\))? )?fn %s\b" % re.escape(name), text, re.M))
    if len(found) != 1:
        raise ValueError(f"fn {name}: {len(found)} definitions, expected exactly one")
    i = text.index("{", found[0].end())
    depth, j = 0, i
    while j < len(text):
        k = skip_string_or_comment(text, j)
        if k != j:
            j = k
            continue
        if text[j] == "{":
            depth += 1
        elif text[j] == "}":
            depth -= 1
            if depth == 0:
                return i, j + 1
        j += 1
    raise ValueError(f"fn {name}: no end")


def stubbed(text, name, ident):
    start, end = body_span(text, name)
    if MARK in text[start:end]:
        raise ValueError(f"fn {name} is stubbed already")
    return text[:start] + '{\n        todo!("%s %s - write this function")\n    }' % (MARK, ident) + text[end:]


def find(ident):
    for e in load():
        if e["id"] == ident:
            return e
    sys.exit(f"no exercise {ident!r}; `scripts/exercise.py list`")


def static():
    problems, ids = [], set()
    page = open(os.path.join(ROOT, "docs", "exercises.md"), encoding="utf-8").read() if os.path.exists(os.path.join(ROOT, "docs", "exercises.md")) else ""
    for e in load():
        if e["id"] in ids:
            problems.append(f"{e['id']}: twice")
        ids.add(e["id"])
        path = os.path.join(ROOT, "course", e["chapter"], e["file"])
        if not os.path.exists(path):
            problems.append(f"{e['id']}: {path} does not exist")
            continue
        try:
            body_span(open(path, encoding="utf-8").read(), e["fn"])
        except ValueError as err:
            problems.append(f"{e['id']}: {err}")
        if f"### {e['title']}" not in page or f"`{e['id']}`" not in page:
            problems.append(f"{e['id']}: not in docs/exercises.md (needs the heading '### {e['title']}' and the id in backticks)")
    try:
        variants = json.load(open(os.path.join(ROOT, "exercises", "wrong.json"), encoding="utf-8"))
    except OSError:
        variants = []
    by_id = {e["id"]: e for e in load()}
    for v in variants:
        e = by_id.get(v["id"])
        if e is None:
            problems.append(f"wrong.json: unknown exercise {v['id']}")
            continue
        text = open(os.path.join(ROOT, "course", e["chapter"], e["file"]), encoding="utf-8").read()
        for old, _ in v["edits"]:
            if text.count(old) != 1:
                problems.append(f"wrong.json: '{v['name']}' of {v['id']}: the text to replace is there {text.count(old)} times, not once")
    if variants and not all(f"`{v['id']}` | {v['name']} |" in page for v in variants):
        problems.append("wrong.json: a wrong version is not in the table of docs/exercises.md")
    return problems


def run(cmd, cwd, env, timeout):
    r = subprocess.run(cmd, cwd=cwd, env=env, shell=True, executable="/bin/bash", capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout + r.stderr


def check(ids):
    limine = os.path.join(ROOT, "vendor", "limine")
    if not os.path.isdir(limine):
        sys.exit("vendor/limine is missing: run `make limine` first")
    env = dict(os.environ, LIMINE_DIR=limine, KERNEL_TEST_TIMEOUT="180")
    results = []
    for e in load():
        if ids and e["id"] not in ids:
            continue
        src = os.path.join(ROOT, "course", e["chapter"])
        with tempfile.TemporaryDirectory() as tmp:
            work = os.path.join(tmp, e["chapter"])
            shutil.copytree(src, work, ignore=shutil.ignore_patterns("target", "build"))
            path = os.path.join(work, e["file"])
            original = open(path, encoding="utf-8").read()
            open(path, "w", encoding="utf-8").write(stubbed(original, e["fn"], e["id"]))
            test = "make test LIMINE_DIR=%s" % limine if e.get("cmd") == "make" else "cd kernel && cargo test"
            prep = "source $HOME/.cargo/env; (make user LIMINE_DIR=%s; make programs LIMINE_DIR=%s) >/dev/null 2>&1; %s" % (limine, limine, test)
            code, out = run(prep, work, env, 1500)
            broken_build = "could not compile" in out or "error[E" in out or "error: " in out and "aborting" in out
            red = code != 0 and not broken_build
            named = MARK in out
            first = re.findall(r"^(\S+::\S+) \.\.\. ", out[: out.rfind(MARK)] if named else out, re.M)
            where = (first[-1] if first else "before the first test") if e.get("cmd") != "make" else "the boot check"
            open(path, "w", encoding="utf-8").write(original)
            os.utime(path)
            # the programs of the user crate are on the test disk: they are made again too (a stub in `user/` is in them)
            code2, out2 = run("source $HOME/.cargo/env; (make user LIMINE_DIR=%s; make programs LIMINE_DIR=%s) >/dev/null 2>&1; %s" % (limine, limine, test), work, env, 1500)
            green = code2 == 0 and ("All tests passed" in out2 or e.get("cmd") == "make")
        status = "ok" if red and green else "FAILED"
        print(f"{e['id']:18} stub: {'red' if red else 'NOT RED'} ({where}{'; the stub panic is in the output' if named else '; the stub panic is NOT in the output'}); original: {'green' if green else 'NOT GREEN'} -> {status}", flush=True)
        results.append(status == "ok")
    print(f"exercises: {sum(results)} of {len(results)} proven")
    return 0 if all(results) else 1


def wrong(ids):
    """Every wrong version of exercises/wrong.json, one chapter copy at a time: red = the chapter's tests catch it, GREEN = they do not."""
    limine = os.path.join(ROOT, "vendor", "limine")
    env = dict(os.environ, LIMINE_DIR=limine, KERNEL_TEST_TIMEOUT="120")
    variants = json.load(open(os.path.join(ROOT, "exercises", "wrong.json"), encoding="utf-8"))
    by_id = {e["id"]: e for e in load()}
    done = []
    for chapter in sorted({by_id[v["id"]]["chapter"] for v in variants}):
        mine = [v for v in variants if by_id[v["id"]]["chapter"] == chapter and (not ids or v["id"] in ids)]
        if not mine:
            continue
        with tempfile.TemporaryDirectory() as tmp:
            work = os.path.join(tmp, chapter)
            shutil.copytree(os.path.join(ROOT, "course", chapter), work, ignore=shutil.ignore_patterns("target", "build"))
            for v in mine:
                e = by_id[v["id"]]
                path = os.path.join(work, e["file"])
                original = open(path, encoding="utf-8").read()
                text = original
                for old, new in v["edits"]:
                    assert text.count(old) == 1, (v["id"], v["name"])
                    text = text.replace(old, new)
                open(path, "w", encoding="utf-8").write(text)
                test = "make test LIMINE_DIR=%s" % limine if e.get("cmd") == "make" else "cd kernel && cargo test"
                code, out = run("source $HOME/.cargo/env; (make user LIMINE_DIR=%s; make programs LIMINE_DIR=%s) >/dev/null 2>&1; %s" % (limine, limine, test), work, env, 900)
                open(path, "w", encoding="utf-8").write(original)
                os.utime(path)
                if "could not compile" in out or "error[E" in out:
                    verdict, where = "DOES NOT COMPILE", ""
                elif code == 0 and ("All tests passed" in out or e.get("cmd") == "make"):
                    verdict, where = "GREEN", ""
                else:
                    names = re.findall(r"^(\S+::\S+) \.\.\. ", out, re.M)
                    verdict = "red"
                    where = names[-1] if names else ("the boot check" if e.get("cmd") == "make" else "before the first test")
                    if "timed out" in out.lower() or "timeout" in out.lower() and code in (124, 137):
                        where += " (timeout)"
                print(json.dumps({"id": v["id"], "name": v["name"], "verdict": verdict, "where": where}), flush=True)
                done.append(verdict)
    print(f"wrong versions: {done.count('red')} red, {done.count('GREEN')} GREEN, {done.count('DOES NOT COMPILE')} do not compile, of {len(done)}")
    return 0


def selftest():
    text = 'pub fn f(x: u8) -> u8 {\n    let s = "}{";\n    if x > 1 { 2 } else { 3 } // }\n}\nfn g() {}\n'
    s = stubbed(text, "f", "t")
    ok = s.endswith("}\nfn g() {}\n") and "todo!" in s and "}{" not in s
    try:
        stubbed(s, "f", "t")
        ok = False
    except ValueError:
        pass
    print("exercise selftest:", "ok" if ok else "FAILED")
    return 0 if ok else 1


def main():
    a = sys.argv[1:]
    if a[:1] == ["--selftest"]:
        sys.exit(selftest())
    if a[:1] == ["list"]:
        for e in load():
            print(f"{e['id']:18} chapter {e['chapter']:18} {e['file']}::{e['fn']}  {e['title']}")
    elif a[:1] == ["static"]:
        problems = static()
        for p in problems:
            print("FAIL ", p)
        print(f"exercises: {len(load())} exercises, {len(problems)} problems")
        sys.exit(1 if problems else 0)
    elif a[:1] == ["stub"] and len(a) == 3:
        e = find(a[2])
        path = os.path.join(a[1], e["file"])
        text = open(path, encoding="utf-8").read()
        open(path, "w", encoding="utf-8").write(stubbed(text, e["fn"], e["id"]))
        print(f"{path}: the body of `{e['fn']}` is `todo!` now. Run `make test` in {a[1]}.")
    elif a[:1] == ["wrong"]:
        sys.exit(wrong(a[1:]))
    elif a[:1] == ["check"]:
        sys.exit(check(a[1:]))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
