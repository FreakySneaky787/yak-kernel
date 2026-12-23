#!/usr/bin/env python3
"""Checks docs/glossary.md (`make docs-check`).

Every entry is `- **term** – definition [chapter N](course/NN-slug.md)`. The script checks that
- the entries are in alphabetical order (case ignored) and no term occurs twice,
- the link points to a page that exists and N is the number of that page,
- the term occurs in that page as a whole word (case ignored; a plural `s` is allowed).
It does not check that the definition is right.

Usage: scripts/check-glossary.py [--selftest]
"""
import os
import re
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
ENTRY = re.compile(r"^- \*\*(.+?)\*\* – .* \[chapter (\d+)\]\(course/(\d\d-[a-z0-9-]+)\.md\)$")


def check(text, pages_dir):
    problems, seen, last = [], set(), ""
    entries = [l for l in text.splitlines() if l.startswith("- **")]
    if not entries:
        return ["no entries"]
    for line in entries:
        m = ENTRY.match(line)
        if not m:
            problems.append(f"cannot read: {line[:60]!r}")
            continue
        term, number, slug = m.group(1), int(m.group(2)), m.group(3)
        if term.lower() in seen:
            problems.append(f"{term}: twice")
        seen.add(term.lower())
        if term.lower() < last:
            problems.append(f"{term}: not in alphabetical order (after {last!r})")
        last = term.lower()
        path = os.path.join(pages_dir, slug + ".md")
        if int(slug[:2]) != number:
            problems.append(f"{term}: chapter {number} but the link goes to {slug}")
        if not os.path.exists(path):
            problems.append(f"{term}: {slug}.md does not exist")
            continue
        page = open(path, encoding="utf-8").read()
        if not re.search(r"(?<![\w-])" + re.escape(term) + r"s?(?![\w-])", page, re.I):
            problems.append(f"{term}: does not occur in {slug}.md")
    return problems


def selftest():
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        open(os.path.join(d, "01-a.md"), "w").write("a Frame is here")
        good = "- **frame** – x [chapter 1](course/01-a.md)\n"
        ok = check(good, d) == []
        ok = ok and any("does not occur" in p for p in check(good.replace("frame", "page"), d))
        ok = ok and any("alphabetical" in p for p in check("- **b** – x [chapter 1](course/01-a.md)\n- **a** – x [chapter 1](course/01-a.md)\n", d))
        ok = ok and any("link goes" in p for p in check(good.replace("chapter 1]", "chapter 2]"), d))
    print("check-glossary selftest:", "ok" if ok else "FAILED")
    return 0 if ok else 1


def main():
    if "--selftest" in sys.argv:
        sys.exit(selftest())
    problems = check(open(os.path.join(ROOT, "docs", "glossary.md"), encoding="utf-8").read(), os.path.join(ROOT, "docs", "course"))
    for p in problems:
        print("FAIL ", p)
    print(f"check-glossary: {len(problems)} problems")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
