#!/usr/bin/env python3
"""counterchecks.py - counts the counter-checks that the course pages report (chapter 36).

A counter-check is a line of the kernel that was broken on purpose to see whether a test notices. Since chapter 32 the pages list them in a table whose header says
"what I broke"; the script reads those tables, nothing else: `| id | what I broke | what went red |`. A row counts as a *survivor* (nothing went red) if its result
says "nothing went red" / "nothing red", as *not a mutation* if it is a run of the whole kernel with another setting (it says "see the transcript"), as *hang* if the result says that the test hangs (the timeout of the harness), and otherwise as *killed*; "nothing went red - the first time" is
*survived first*: the test that was missing was written and went red afterwards (the page says so). Whether a row says that is read by words - it is counting, not judging. The earlier chapters report their counter-checks in prose; the script does not guess at those - it names the pages without a table.
"""
import glob, os, re, sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "docs", "course")


def rows_of(path):
    text = open(path, encoding="utf-8").read()
    lines = text.split("\n")
    rows = []
    for i, line in enumerate(lines):
        if re.match(r"\|\s*\|\s*what I broke\s*\|", line):
            j = i + 2  # skip the separator line
            while j < len(lines) and lines[j].startswith("|"):
                cells = [c.strip() for c in lines[j].strip().strip("|").split("|")]
                if len(cells) >= 3:
                    rows.append((cells[0], cells[1], " | ".join(cells[2:])))
                j += 1
    return rows


def classify(result):
    low = result.lower()
    if "nothing went red" in low or "nothing red" in low or "went green" in low:
        # "nothing went red - the first time": the test that was missing was written afterwards and went red then
        return "survived first" if "the first time" in low else "survivor"
    if "see the transcript" in low:
        return "not a mutation"
    hangs = ("the test hangs", "test hangs", "hangs (", "never ends", "timeout after", "s timeout", "-second timeout")
    if any(word in low for word in hangs):
        return "hang"
    return "killed"


def main():
    KINDS = ["killed", "hang", "survived first", "survivor", "not a mutation"]
    total = {k: 0 for k in KINDS}
    print("| chapter | rows | killed | hang | survived at first (then killed) | survived for good | not a mutation |")
    print("|---|---|---|---|---|---|---|")
    without = []
    for path in sorted(glob.glob(os.path.join(ROOT, "[0-9][0-9]-*.md"))):
        name = os.path.basename(path)[:2]
        rows = rows_of(path)
        if not rows:
            without.append(name)
            continue
        count = {k: 0 for k in KINDS}
        for _, _, result in rows:
            count[classify(result)] += 1
        for k in total:
            total[k] += count[k]
        print(f"| {name} | {len(rows)} | {count['killed']} | {count['hang']} | {count['survived first']} | {count['survivor']} | {count['not a mutation']} |")
    rows_total = sum(total.values())
    print(f"| all | {rows_total} | {total['killed']} | {total['hang']} | {total['survived first']} | {total['survivor']} | {total['not a mutation']} |")
    print()
    print("pages without such a table (prose only, not counted): " + ", ".join(without))
    mutations = rows_total - total["not a mutation"]
    killed = total["killed"] + total["hang"]
    if mutations:
        print(f"of {mutations} rows that are mutations: {killed} killed at once, {total['survived first']} survived first and were killed after a test was added, "
              f"{total['survivor']} survived for good ({killed / mutations:.0%} killed at once)")


if __name__ == "__main__":
    main()
