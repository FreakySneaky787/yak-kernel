#!/usr/bin/env python3
"""Checks docs/diagrams.md against the source (`make docs-check`).

The pictures are text; what can be checked is the numbers. The page ends with a block whose info string is `constants`: one line `NAME = value  file`
per number. For each line the script finds `const NAME: ... = value;` in course/36-failure/kernel/src/<file> (the final kernel of the course) and compares
the value (underscores ignored). It also compares the variants of `enum State` and `enum Wait` in task.rs with the lists the page names.

Usage: scripts/check-diagrams.py [--selftest]
"""
import os
import re
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
SRC = os.path.join(ROOT, "course", "36-failure", "kernel", "src")
PAGE = os.path.join(ROOT, "docs", "diagrams.md")
LINE = re.compile(r"^(\w+) = (\S+)\s+(\S+\.rs)$")


def num(text):
    return int(text.replace("_", ""), 0)


def const_value(source, name):
    m = re.search(r"\bconst %s: [\w<>\[\]; ]+ = ([^;]+);" % re.escape(name), source)
    return m.group(1).strip() if m else None


def variants(source, enum):
    m = re.search(r"pub enum %s \{(.*?)\n\}" % enum, source, re.S)
    if not m:
        return None
    body = re.sub(r"///.*", "", m.group(1))
    return [re.match(r"\s*(\w+)", v).group(1) for v in body.split(",") if v.strip()]


def check(page_text, src_dir):
    problems = []
    block = re.search(r"^```constants\n(.*?)^```", page_text, re.M | re.S)
    if not block:
        return ["no ```constants block in docs/diagrams.md"]
    lines = [l for l in block.group(1).splitlines() if l.strip()]
    for line in lines:
        m = LINE.match(line.strip())
        if not m:
            problems.append(f"cannot read the line: {line!r}")
            continue
        name, value, file = m.groups()
        path = os.path.join(src_dir, file)
        if not os.path.exists(path):
            problems.append(f"{file} does not exist")
            continue
        found = [v for v in re.findall(r"\bconst %s: [\w<>\[\]; ]+ = ([^;]+);" % re.escape(name), open(path, encoding="utf-8").read())]
        if not found:
            problems.append(f"{file}: no `const {name}`")
            continue
        try:
            same = any(num(value) == num(f.strip().replace("u64", "").replace("usize", "").replace("u8", "")) for f in found)
        except ValueError:
            same = any(value.replace("_", "") == f.strip().replace("_", "") for f in found)
        if not same:
            problems.append(f"{file}: const {name} is {found}, the page says {value}")
    task = open(os.path.join(src_dir, "task.rs"), encoding="utf-8").read()
    for enum, expected in (("State", ["Ready", "Running", "Blocked", "Dead"]), ("Wait", ["Until", "Input", "Join", "Event"])):
        got = variants(task, enum)
        if got != expected:
            problems.append(f"task.rs: enum {enum} has {got}, the page names {expected}")
    return problems


def selftest():
    good = "```constants\nA = 0x1_0\tx.rs\n```\n"
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        open(os.path.join(d, "x.rs"), "w").write("pub const A: u64 = 0x10;\n")
        open(os.path.join(d, "task.rs"), "w").write("pub enum State {\n    Ready,\n    Running,\n    Blocked(Wait),\n    Dead,\n}\npub enum Wait {\n    Until(u64),\n    Input,\n    Join(Id),\n    Event(u64),\n}\n")
        ok = check(good, d) == []
        bad = check(good.replace("0x1_0", "0x11"), d)
        ok = ok and len(bad) == 1 and "const A" in bad[0]
    print("check-diagrams selftest:", "ok" if ok else "FAILED")
    return 0 if ok else 1


def main():
    if "--selftest" in sys.argv:
        sys.exit(selftest())
    problems = check(open(PAGE, encoding="utf-8").read(), SRC)
    for p in problems:
        print("FAIL ", p)
    print(f"check-diagrams: {len(problems)} problems")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
