#!/usr/bin/env python3
"""Lint a video script (SOP stage 2): it measures, it does not judge taste.

Usage:
    python3 marketing/studio/scripts/check_script.py <script.md> [more.md ...]
        [--claims FILE | --no-claims] [--wps N] [--json]

Exit code 1 when any check FAILs, 2 on bad usage or an unreadable file; WARN and
INFO never fail. Every message is `file:line: LEVEL check: message`.

The script (`marketing/studio/videos/<slug>/script.md`) holds one or more Markdown
shot tables. A table is read when its header has a `time` column; the others
(Voice, On screen, Footage, Beat, Sound) are matched loosely:

    | Time | Beat | Footage | On screen | Voice | Sound |
    |---|---|---|---|---|---|
    | 0.0–3.0 | Situation | two tracks | TWO TEMPOS. | "Two tracks." | hum |
    | 3.0–7.5 | Annoyance (so) | both play | — | "The kicks flam." | flam |

What it checks, and where each rule comes from:

- pace (FAIL): voice words per second of each beat's window, at most 2.4
  (`marketing/video-sop.md` stage 2; 2.2 for a calm read: `--wps 2.2`, or a
  `wps: 2.2` line above the first table). Only words inside quotes in the Voice
  cell count when it has quotes, so stage notes like `then nothing` are skipped.
  Needs timings; a table without them is reported once and skipped.
- screen (FAIL): on-screen words at most two lines a title (`<br>` or ` / `
  splits them), 42 characters a line and 20 characters a second (SOP stage 2).
  When the cell marks words with **bold** or quotes, only those count, each
  marked stretch as one title; otherwise the whole cell is one title.
- timing (FAIL): a time that is not start-end, an overlap over 0.5 s (the SOP's
  longest dissolve), a gap over 0.25 s between beats, a first beat not at 0.
- causality (FAIL): "and then" anywhere in a Voice, On screen or Beat cell.
  Beats join with but, so or until (storytelling guide 2a-3); a Beat cell after
  the first without one of those is a WARN.
- C1 (FAIL): the SOP's evergreen grep (stage 7, C1) over every line of the file.
- C3 (FAIL): the storytelling guide's voice grep (2a-7, C3) over every line,
  except that the em dash is checked only in On screen cells, where a lone `—`
  still means an empty cell. Shapes the grep cannot see (the negation list, the
  colon reveal, the fragment drumbeat, "actually") are WARNs in Voice and On
  screen cells.
- A C1 or C3 hit whose matched text also appears in the claim ledger
  (`claims.md` beside the script, or `--claims FILE`) is a WARN instead: the SOP
  allows a hit "only where the ledger says why".
- placeholder (FAIL): `[TK]`, `[TK: …]` or `[NEED: …]` left in the file.
- claim (WARN): a number in a Voice or On screen cell that the ledger lacks.
- ai-tell, ear, hook, footage (WARN): phrases that read as machine copy, spoken
  sentences over 20 words, a hook with no words or a weak opener, a beat with no
  footage.

Adapted from `video-script/scripts/check_script.py` in vargHQ/skills at commit
75f4575491fefad0afcc718e1d042ea3c2af160c, that file under
https://github.com/vargHQ/skills/blob/75f4575491fefad0afcc718e1d042ea3c2af160c/
Changes from it: our shot table and its columns, the SOP's word and caption
limits, the C1 and C3 checks, the ledger allowance, placeholders, file:line
output and several files a run; its shot-length, call-to-action and
header-length checks are gone. Its MIT licence follows and applies to the parts
taken from it.

MIT License

Copyright (c) 2026 vargai Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"""
import itertools
import json
import os
import re
import sys

WPS = 2.4  # SOP stage 2: voice words a second of the voice window (2.2 calm)
SCREEN_LINES = 2  # SOP stage 2: on-screen words, two lines at most
SCREEN_LINE_CHARS = 42  # ... 42 characters a line
SCREEN_CPS = 20  # ... 20 characters a second
DISSOLVE = 0.5  # SOP stage 4: beats may overlap by a 0.3-0.5 s dissolve
GAP = 0.25  # seconds of silence between beats that count as a gap
LONG_SENTENCE = 20  # words; a longer spoken sentence is hard to follow by ear

# SOP stage 7, C1, as written there (a grep -Ei pattern; Python's re reads it the
# same way). Split by implicit concatenation only; the test pins its hash.
C1 = re.compile(
    r"\bv?[0-9]+\.[0-9]+\.[0-9]+\b"
    r"|\b[0-9]+ (tools|commands|crates|providers|models|languages)\b"
    r"|claude-[a-z0-9-]+|\b(opus|sonnet|haiku|fable)\b"
    r"|\b-?[0-9.]+ ?(lufs|dbtp|bpm|hz|khz)\b"
    r"|\b[A-G](#|b)? ?(major|minor)\b|unsigned",
    re.IGNORECASE,
)
# Storytelling guide 2a-7, C3, as written there, without the em dash (checked per
# cell below). Split by implicit concatenation only; the test pins its hash.
C3 = re.compile(
    r"seamless|leverag|unlock|unleash|supercharg|elevat|empower|streamlin"
    r"|game.?changer|revolution|cutting.edge"
    r"|next.level|ai.powered|workflow|\bsolution|journey|landscape|delve|robust"
    r"|effortless|magic|few clicks"
    r"|excited|not just|more than just|it's not .*, it's"
    r"|the (result|best part|catch)\?|here's the (secret|thing)"
    r"|let me be honest|real talk|honestly\?|have you ever|imagine|in today's"
    r"|hey guys|in this video"
    r"|\b(truly|incredibly|literally|simply)\b",
    re.IGNORECASE,
)
# 2a-7 shapes the C3 grep does not catch. (regex, label)
SHAPES = [
    (r"\bno [\w' -]{1,25}[.,;]\s*no [\w' -]{1,25}[.,;]",
     "the negation list ('No X. No Y. Just Z.')"),
    (r"\b(one word|here's (how|why|what)|the secret|the answer)\s*:",
     "the colon reveal"),
    (r"\bactually\b", "the empty intensifier 'actually'"),
    (r"(^|[.!?]\s+)not [\w' -]{1,25}\.\s+[\w' -]{1,25}\.",
     "the contrast reveal ('Not X. Y.')"),
]
# From the upstream lint: phrases that read as machine-written copy and that C3
# does not already cover.
AI_TELLS = [
    "tapestry", "testament to", "fast-paced", "ever-evolving", "unlock the power",
    "look no further", "whether you're", "buckle up", "let's dive in", "dive into",
    "without further ado", "isn't just", "here's the thing", "picture this",
    "say goodbye to", "say hello to", "transform the way", "embark", "realm",
    "great question", "excellent question", "you're absolutely right",
]
AI_TELL_PATTERNS = [
    # "It's not a glow. It's a vibe." / "This isn't a tool, it's a revolution."
    ((r"\b(it's|it is|this is|that's|it was|this was|this isn't|it isn't"
      r"|that isn't)\s+(not\s+)?(just\s+|only\s+)?"
      r"(a |an |the )?[\w' -]{1,30}[.,;:\u2014\u2013-]+\s*"
      r"(it's|it is|this is|that's|it was|this was)\b"),
     "it's not X. it's Y"),
]
WEAK_OPENERS = [
    "hey guys", "hi guys", "welcome back", "in this video", "today we're going to",
    "today i'm going to", "have you ever wondered", "did you know",
    "hello everyone", "what's up", "imagine",
]
PLACEHOLDER = re.compile(r"\[\s*(TK\b[^\]]*|NEED\s*:[^\]]*)\]", re.IGNORECASE)
JOINS = re.compile(r"\b(but|so|until)\b", re.IGNORECASE)
NUMBER = re.compile(r"[\d:.]+")
DASHES = re.compile(r"[-–—]+")
EMPTY_CELL = {"", "-", "—", "–", "(none)", "none", "n/a"}
USAGE = __doc__.split("\nMIT License")[0]
TABLE_HINT = "| Time | Beat | Footage | On screen | Voice | Sound |"


class Report:
    """The findings for one file, in the order they were found."""

    def __init__(self, path):
        """Start an empty report for `path`."""
        self.path = path
        self.items = []

    def add(self, line, level, check, msg):
        """Record one finding at `line` (0 for the whole file)."""
        self.items.append({"file": self.path, "line": line, "level": level,
                           "check": check, "msg": msg})


def parse_time(s):
    """Seconds from `12.5`, `12.5s` or `0:12.5`."""
    s = s.strip().lower().rstrip("s").strip()
    if ":" in s:
        m, sec = s.split(":", 1)
        return int(m) * 60 + float(sec)
    return float(s)


def parse_span(t):
    """The start and end text of a `start-end` time, or None.

    Reads a number, optional `s`, a run of dashes and a second number, with
    whitespace allowed between them. It scans left to right with no nested
    quantifiers, so a long line cannot make it backtrack.
    """
    rest = t.lstrip()
    start = NUMBER.match(rest)
    if not start:
        return None
    rest = rest[start.end():].lstrip()
    if rest.startswith("s"):
        rest = rest[1:].lstrip()
    dash = DASHES.match(rest)
    if not dash:
        return None
    rest = rest[dash.end():].lstrip()
    end = NUMBER.match(rest)
    if not end:
        return None
    return start.group(0), end.group(0)


def split_row(line):
    r"""The cells of a table row; `\|` inside a cell stays a literal pipe."""
    cells = re.split(r"(?<!\\)\|", line.strip().strip("|"))
    return [c.strip().replace("\\|", "|") for c in cells]


def timed_header(cols):
    """Whether a table header has a Time column."""
    return any("time" in c for c in cols)


def parse_tables(lines):
    """Every table with a Time column, each a list of (line number, row dict)."""
    tables, cols, rows = [], None, []
    for i, line in enumerate(lines, 1):
        if line.strip().startswith("|"):
            cells = split_row(line)
            if cols is None:
                cols = [c.lower() for c in cells]
                rows = []
                continue
            if all(re.fullmatch(r":?-{2,}:?", c) for c in cells if c):
                continue
            rows.append((i, dict(zip(cols, cells))))
        else:
            if cols is not None and timed_header(cols):
                tables.append(rows)
            cols, rows = None, []
    if cols is not None and timed_header(cols):
        tables.append(rows)
    return tables


def col(row, *names):
    """The first cell whose header contains one of `names`, else ""."""
    for k, v in row.items():
        if any(n in k for n in names):
            return v
    return ""


def is_empty(cell):
    """Whether a cell is blank or a placeholder such as `—` or `(none)`."""
    return cell.strip().strip("*_").lower() in EMPTY_CELL


def voice_text(cell):
    """The words a voice cell says: the quoted text if any, else the cell."""
    if is_empty(cell):
        return ""
    quoted = re.findall(r"[\"“]([^\"”]*)[\"”]", cell)
    text = " ".join(quoted) if quoted else cell
    return re.sub(r"\[[^\]]*\]|\([^)]*\)", " ", text).replace("<br>", " ")


def screen_titles(cell):
    """The words a screen cell shows, as a list of titles of lines.

    When the cell marks text with **bold** or quotes, each marked stretch is one
    title (the rest describes the shot); otherwise the whole cell is one title.
    """
    if is_empty(cell):
        return []
    cell = re.sub(r"\[[^\]]*\]", " ", cell)
    marked = re.findall(r"\*\*([^*]+)\*\*|[\"“]([^\"”]+)[\"”]", cell)
    parts = [a or b for a, b in marked] if marked else [cell.strip().strip("*_")]
    titles = []
    for part in parts:
        lines = [p.strip() for p in re.split(r"<br\s*/?>|\s/\s", part) if p.strip()]
        if lines:
            titles.append(lines)
    return titles


def words(s):
    """The words of a line, numbers and contractions included."""
    return re.findall(r"[A-Za-z0-9][A-Za-z0-9'’%$.,-]*", s)


def ledger_text(script_path, claims_arg):
    """The claim ledger's text and path: (None, None) when there is none to read.

    A missing ledger the user named comes back as (None, path) so it is reported.
    """
    if claims_arg == "":
        return None, None
    here = os.path.dirname(os.path.abspath(script_path))
    path = claims_arg or os.path.join(here, "claims.md")
    if not os.path.isfile(path):
        return None, path if claims_arg else None
    # The person running the lint chooses which files it reads.
    with open(path, encoding="utf-8") as f:  # skipcq: PTC-W6004
        return f.read(), path


def resolve_wps(lines, wps_arg):
    """The voice rate: `--wps`, else a `wps:` line above the first table, else 2.4."""
    wps = wps_arg
    if wps is None:
        for line in lines:
            if line.strip().startswith("|"):
                break
            m = re.match(r"^\s*wps\s*:\s*([\d.]+)", line, re.IGNORECASE)
            if m:
                wps = float(m.group(1))
                break
    return wps or WPS


def check_lines(lines, ledger_low, rep):
    """Whole-file checks on every line: C1, C3 and placeholders."""
    for n, line in enumerate(lines, 1):
        for rx, name in ((C1, "C1"), (C3, "C3")):
            for m in rx.finditer(line):
                hit = m.group(0)
                if ledger_low and hit.strip().lower() in ledger_low:
                    rep.add(n, "WARN", name,
                            f"'{hit}' is excused by the ledger; check it says why")
                else:
                    rule = ("evergreen rule (SOP stage 7)" if name == "C1"
                            else "banned phrase (guide 2a-7)")
                    rep.add(n, "FAIL", name, f"'{hit}' breaks the {rule}; "
                            "rewrite it or give the ledger a reason")
        for m in PLACEHOLDER.finditer(line):
            rep.add(n, "FAIL", "placeholder",
                    f"'{m.group(0)}' left in; fill it or ask the owner")


def parse_beats(rows, rep):
    """The beats of one table, with their times; reports malformed times."""
    beats, untimed = [], False
    for k, (n, r) in enumerate(rows, 1):
        t = col(r, "time")
        span = parse_span(t)
        a = b = None
        if span:
            a, b = parse_time(span[0]), parse_time(span[1])
            if b <= a:
                rep.add(n, "FAIL", "timing", f"beat {k}: '{t}' ends before it starts")
                a = b = None
        elif is_empty(t):
            untimed = True
        else:
            rep.add(n, "FAIL", "timing",
                    f"beat {k}: time '{t}' is not start-end (0.0–3.0 or 0:00-0:03)")
        beats.append({
            "k": k, "line": n, "a": a, "b": b, "beat": col(r, "beat"),
            "voice": col(r, "voice", "spoken", "vo", "narration"),
            "screen": col(r, "screen", "caption", "title", "super"),
            "footage": col(r, "footage", "visual", "shot", "source", "picture"),
        })
    if untimed:
        rep.add(rows[0][0], "INFO", "pace",
                "a beat has no time; pace and caption-rate checks skip it")
    return beats


def check_timing(beats, rep):
    """Overlaps past a dissolve, gaps, and a first beat that is not at 0."""
    timed = [x for x in beats if x["a"] is not None]
    for x, y in itertools.pairwise(timed):
        if y["a"] < x["b"] - DISSOLVE:
            rep.add(y["line"], "FAIL", "timing", f"beat {y['k']} starts at "
                    f"{y['a']}s, inside beat {x['k']} (ends {x['b']}s)")
        elif y["a"] > x["b"] + GAP:
            rep.add(y["line"], "FAIL", "timing", f"gap between beat {x['k']} "
                    f"({x['b']}s) and beat {y['k']} ({y['a']}s)")
    if timed and timed[0] is beats[0] and beats[0]["a"] > 0.01:
        rep.add(beats[0]["line"], "FAIL", "timing", "first beat does not start at 0")


def check_rates(x, w, lines_on, wps, rep):
    """Voice words and on-screen characters a second of the beat's window."""
    d = x["b"] - x["a"]
    if w and w > d * wps + 1e-9:
        rep.add(x["line"], "FAIL", "pace",
                f"beat {x['k']}: {w} voice words in {d:.1f}s = {w / d:.2f} a second "
                f"(max {wps}); cut words or add time")
    chars = sum(len(s) for s in lines_on)
    if chars and chars > d * SCREEN_CPS:
        rep.add(x["line"], "FAIL", "screen",
                f"beat {x['k']}: {chars} on-screen characters in {d:.1f}s = "
                f"{chars / d:.0f} a second (max {SCREEN_CPS})")


def check_screen(x, titles, lines_on, rep):
    """Lines a title, characters a line, and em dashes in on-screen words."""
    for t in titles:
        if len(t) > SCREEN_LINES:
            rep.add(x["line"], "FAIL", "screen", f"beat {x['k']}: {len(t)} "
                    f"on-screen lines in one title (max {SCREEN_LINES})")
    for s in lines_on:
        if len(s) > SCREEN_LINE_CHARS:
            rep.add(x["line"], "FAIL", "screen",
                    f"beat {x['k']}: on-screen line of {len(s)} characters "
                    f"(max {SCREEN_LINE_CHARS}): '{s[:50]}'")
        if "—" in s:
            rep.add(x["line"], "FAIL", "C3",
                    f"beat {x['k']}: em dash in on-screen words (guide 2a-7)")


def check_joins(x, rep):
    """'and then' in a cell, and a Beat cell with no but, so or until."""
    cells = (("Voice", x["voice"]), ("On screen", x["screen"]), ("Beat", x["beat"]))
    for name, cell in cells:
        if re.search(r"\band then\b", cell, re.IGNORECASE):
            rep.add(x["line"], "FAIL", "causality", f"beat {x['k']}: 'and then' in "
                    f"{name}; join beats with but, so or until (guide 2a-3)")
    if x["k"] > 1 and x["beat"] and not JOINS.search(x["beat"]):
        rep.add(x["line"], "WARN", "causality",
                f"beat {x['k']}: Beat cell names no joining word (but, so, until)")


def check_phrases(x, segments, rep):
    """The 2a-7 shapes and the upstream machine-copy phrases, per segment."""
    for name, seg in segments:
        low = seg.lower().replace("’", "'").replace("‘", "'")
        if not low.strip():
            continue
        for rx, label in SHAPES:
            if re.search(rx, low):
                rep.add(x["line"], "WARN", "C3", f"beat {x['k']} {name}: {label}")
        for p in AI_TELLS:
            if re.search(r"\b" + re.escape(p) + r"\b", low):
                rep.add(x["line"], "WARN", "ai-tell", f"beat {x['k']} {name}: "
                        f"'{p}' reads as machine copy; say the concrete thing")
        for rx, label in AI_TELL_PATTERNS:
            if re.search(rx, low):
                rep.add(x["line"], "WARN", "ai-tell",
                        f"beat {x['k']} {name}: '{label}' shape")


def check_sentences(x, spoken, rep):
    """Spoken sentences too long for the ear, and three fragments in a row."""
    sentences = [s for s in re.split(r"[.!?]+", spoken) if s.strip()]
    for s in sentences:
        if len(s.split()) > LONG_SENTENCE:
            rep.add(x["line"], "WARN", "ear", f"beat {x['k']}: spoken sentence of "
                    f"{len(s.split())} words; split it for the ear")
    short_run = 0
    for s in sentences:
        short_run = short_run + 1 if len(s.split()) <= 2 else 0
        if short_run == 3:
            rep.add(x["line"], "WARN", "C3", f"beat {x['k']}: three fragments in "
                    "a row (the fragment drumbeat)")


def check_numbers(x, fields, ledger, rep):
    """Numbers in the voice and on screen that the ledger does not contain."""
    for field in fields:
        for m in re.finditer(r"\d[\d,.:]*", field):
            num = m.group(0).rstrip(".,:")
            if num and num not in ledger and num.replace(",", "") not in ledger:
                rep.add(x["line"], "WARN", "claim", f"beat {x['k']}: '{num}' is not "
                        "in the ledger; every number needs a row")


def check_beat(x, wps, ledger, rep):
    """Every per-beat check; returns (voice words, seconds) for the totals."""
    spoken = voice_text(x["voice"])
    w = len(words(spoken))
    titles = screen_titles(x["screen"])
    lines_on = [s for t in titles for s in t]
    voiced = (0, 0.0)
    if x["a"] is not None:
        if w:
            voiced = (w, x["b"] - x["a"])
        check_rates(x, w, lines_on, wps, rep)
    check_screen(x, titles, lines_on, rep)
    check_joins(x, rep)
    shown = " ".join(lines_on)
    check_phrases(x, (("voice", spoken), ("on screen", shown)), rep)
    check_sentences(x, spoken, rep)
    if ledger is not None:
        check_numbers(x, (spoken, shown), ledger, rep)
    if is_empty(x["footage"]):
        rep.add(x["line"], "WARN", "footage",
                f"beat {x['k']} names no footage; every beat says what we see")
    return voiced


def check_hook(h, rep):
    """The first beat has words, and does not open on a weak phrase."""
    titles = screen_titles(h["screen"])
    if not (voice_text(h["voice"]).strip() or titles):
        rep.add(h["line"], "WARN", "hook", "first beat has no words on screen or in "
                "the voice (SOP: words on screen by 0.5 s)")
    shown = " ".join(s for t in titles for s in t)
    first = (voice_text(h["voice"]) or shown).lower().strip(' "“')
    for p in WEAK_OPENERS:
        if first.startswith(p):
            rep.add(h["line"], "WARN", "hook",
                    f"opens with '{p}': start on the person, the clock or the problem")


def check_table(rows, wps, ledger, rep):
    """Every check on one shot table."""
    beats = parse_beats(rows, rep)
    check_timing(beats, rep)
    total_words = total_window = 0.0
    for x in beats:
        w, d = check_beat(x, wps, ledger, rep)
        total_words += w
        total_window += d
    check_hook(beats[0], rep)
    if total_window:
        rate = total_words / total_window
        rep.add(rows[0][0], "INFO", "pace",
                f"{total_words:.0f} voice words over {total_window:.1f}s of voiced "
                f"beats = {rate:.2f} a second (max {wps})")


def check_file(path, wps_arg, claims_arg):
    """Lint one script; the findings, in the order they were found."""
    rep = Report(path)
    # The person running the lint chooses which files it reads.
    with open(path, encoding="utf-8") as f:  # skipcq: PTC-W6004
        lines = f.read().splitlines()
    ledger, ledger_path = ledger_text(path, claims_arg)
    if ledger_path and ledger is None:
        rep.add(0, "WARN", "claim", f"claim ledger {ledger_path} not found; "
                "C1/C3 hits cannot be excused and numbers go unchecked")
    wps = resolve_wps(lines, wps_arg)
    check_lines(lines, ledger.lower() if ledger else "", rep)
    tables = parse_tables(lines)
    if tables:
        for rows in tables:
            if rows:
                check_table(rows, wps, ledger, rep)
    else:
        rep.add(0, "FAIL", "table", "no shot table found (a Markdown table with "
                f"a Time column: {TABLE_HINT})")
    return rep.items


def parse_args(argv):
    """Options and files from the command line, or an exit code to stop with."""
    opts = {"files": [], "json": False, "claims": None, "wps": None}
    it = iter(argv)
    for a in it:
        if a == "--json":
            opts["json"] = True
        elif a == "--no-claims":
            opts["claims"] = ""
        elif a == "--claims":
            opts["claims"] = next(it, None)
        elif a == "--wps":
            try:
                opts["wps"] = float(next(it, ""))
            except ValueError:
                print("--wps needs a number", file=sys.stderr)
                return None, 2
        elif a in ("-h", "--help"):
            print(USAGE)
            return None, 0
        else:
            opts["files"].append(a)
    if not opts["files"] or (opts["claims"] is None and "--claims" in argv):
        print(USAGE, file=sys.stderr)
        return None, 2
    return opts, None


def report(res, json_out):
    """Print the findings as JSON or as `file:line` lines with a count."""
    if json_out:
        print(json.dumps(res, indent=1))
        return
    for r in res:
        print(f"{r['file']}:{r['line']}: {r['level']} {r['check']}: {r['msg']}")
    n = {lvl: sum(r["level"] == lvl for r in res) for lvl in ("FAIL", "WARN")}
    print(f"\n{n['FAIL']} fail, {n['WARN']} warn")


def main(argv):
    """Run the lint from the command line; returns the exit code."""
    opts, code = parse_args(argv)
    if opts is None:
        return code
    res = []
    for path in opts["files"]:
        try:
            found = check_file(path, opts["wps"], opts["claims"])
        except OSError as e:
            print(f"{path}: cannot read: {e}", file=sys.stderr)
            return 2
        res += sorted(found, key=lambda r: r["line"])
    report(res, opts["json"])
    return 1 if any(r["level"] == "FAIL" for r in res) else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
