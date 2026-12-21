"""Tests for check_script.py, the video-script lint.

Run: python3 -m unittest discover -s marketing/studio/scripts -p "test_*.py"
"""
import hashlib
import importlib.util
import os
import subprocess
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
_SPEC = importlib.util.spec_from_file_location(
    "check_script", os.path.join(HERE, "check_script.py"))
check_script = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(check_script)

HEAD = (
    "| Time | Beat | Footage | On screen | Voice | Sound |\n"
    "|---|---|---|---|---|---|\n"
)


def row(time_, beat="Situation", footage="app", screen="HI", voice="", sound=""):
    """One shot-table row."""
    return f"| {time_} | {beat} | {footage} | {screen} | {voice} | {sound} |\n"


CLEAN = HEAD + (
    row("0.0–3.0", footage="the app, two tracks", screen="TWO TRACKS. TWO TEMPOS.",
        voice='"Two tracks, two tempos."', sound="room hum")
    + row("3.0–7.5", beat="Annoyance (so)", footage="both tracks together",
          screen="—", voice='"Play them together and the kicks flam." then nothing',
          sound="the flam")
    + row("7.4–12.0", beat="Turn (until)", footage="the composer",
          screen="KEEP ITS PITCH", voice="(none)", sound="tick on send")
)


def sha(text):
    """The SHA-256 of a string, in hex."""
    return hashlib.sha256(text.encode()).hexdigest()


def fails(res):
    """The (check, line) pairs of every FAIL in a result list."""
    return {(r["check"], r["line"]) for r in res if r["level"] == "FAIL"}


class PatternTest(unittest.TestCase):
    """The copied patterns stay byte-identical to their sources."""

    def test_c1_and_c3_are_the_documented_greps(self):
        """C1 (SOP stage 7) and C3 (guide 2a-7) were only split across lines."""
        # Hashes of the single-line patterns as first committed (2b54ae4f).
        self.assertEqual(
            sha(check_script.C1.pattern),
            "e6b97c48a6a5198008721936472ae94491f29e3cde3146042c294b516c40b0a9")
        self.assertEqual(
            sha(check_script.C3.pattern),
            "56255528e197360e95ab4481b8041a64262d83dcf499a6f8fb9cee2f25f6ec94")
        self.assertEqual(
            sha(check_script.AI_TELL_PATTERNS[0][0]),
            "6decff83f5d6db42e8d19b5a11adfe260d7db76a8ebd66d0310eca2e96a439bb")

    def test_c1_matches_the_sop(self):
        """C1 is the SOP's grep pattern, when the SOP is beside this checkout."""
        sop = os.path.join(HERE, "..", "..", "video-sop.md")
        if not os.path.isfile(sop):
            self.skipTest("marketing/video-sop.md not found")
        with open(sop, encoding="utf-8") as f:
            text = f.read()
        self.assertIn(f'grep -nEi "{check_script.C1.pattern}"', text)

    def test_span_parser(self):
        """parse_span reads start-end times as the old regex did."""
        cases = {
            "0.0–3.0": ("0.0", "3.0"),
            " 0:00-0:03 ": ("0:00", "0:03"),
            "12.5s — 16.0s": ("12.5", "16.0"),
            "3 s--4": ("3", "4"),
            "3.0": None,
            "abc": None,
            "3 - x": None,
            "": None,
        }
        for text, want in cases.items():
            with self.subTest(text=text):
                self.assertEqual(check_script.parse_span(text), want)

    def test_span_parser_is_linear(self):
        """A long line of spaces with no end cannot make the time parser stall."""
        line = "1" + " " * 200_000 + "s" + " " * 200_000 + "x"
        start = time.perf_counter()
        self.assertIsNone(check_script.parse_span(line))
        self.assertIsNone(check_script.parse_span("1" * 200_000 + "-" * 200_000))
        self.assertLess(time.perf_counter() - start, 1.0)


class LintTest(unittest.TestCase):
    """The checks, run on small scripts written to a temporary folder."""

    def setUp(self):
        """Make a temporary folder for the script and its ledger."""
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)

    def lint(self, script, claims=None, wps=None):
        """Write `script` (and `claims` as claims.md) and lint it."""
        path = os.path.join(self.dir.name, "script.md")
        with open(path, "w", encoding="utf-8") as f:
            f.write(script)
        if claims is not None:
            ledger = os.path.join(self.dir.name, "claims.md")
            with open(ledger, "w", encoding="utf-8") as f:
                f.write(claims)
        return check_script.check_file(path, wps, None)

    def test_clean_script_has_no_fail(self):
        """A dissolve, an empty `—` cell and 'then nothing' are all fine."""
        self.assertEqual(fails(self.lint(CLEAN)), set())

    def test_pace_counts_quoted_words_against_the_window(self):
        """Six quoted words in 2 s is too fast; four is not."""
        fast = row("0.0–2.0", voice='"one two three four five six"')
        self.assertIn(("pace", 3), fails(self.lint(HEAD + fast)))
        ok = row("0.0–2.0", voice='"one two three four"')
        self.assertEqual(fails(self.lint(HEAD + ok)), set())

    def test_calm_read_header(self):
        """A `wps:` line lowers the rate; --wps overrides it."""
        voice = '"one two three four five six seven eight nine ten eleven twelve"'
        script = "wps: 2.2\n\n" + HEAD + row("0.0–5.0", voice=voice)
        self.assertTrue(any(c == "pace" for c, _ in fails(self.lint(script))))
        self.assertEqual(fails(self.lint(script, wps=2.4)), set())

    def test_screen_limits(self):
        """Three lines in a title, and a line over 42 characters, fail."""
        long_line = "THIS LINE IS FAR LONGER THAN FORTY TWO CHARACTERS"
        res = self.lint(HEAD + row("0.0–1.0", screen="A<br>B<br>C")
                        + row("1.0–3.0", beat="Turn (so)", screen=long_line))
        checks = [c for c, _ in fails(res)]
        self.assertIn(("screen", 3), fails(res))
        self.assertIn(("screen", 4), fails(res))
        self.assertGreaterEqual(checks.count("screen"), 2)

    def test_em_dash_in_words_on_screen(self):
        """An em dash inside on-screen words fails C3."""
        res = self.lint(HEAD + row("0.0–3.0", screen="ONE — TWO"))
        self.assertIn(("C3", 3), fails(res))

    def test_and_then(self):
        """'and then' in the voice fails."""
        res = self.lint(HEAD + row("0.0–5.0", voice='"Load it and then play it."'))
        self.assertIn(("causality", 3), fails(res))

    def test_c1_c3_and_placeholders(self):
        """A tempo, a banned word and [TK] each fail."""
        res = self.lint(HEAD + row("0.0–5.0", screen="[TK]",
                                   voice='"Seamless, at 128 BPM."'))
        self.assertTrue({("C1", 3), ("C3", 3), ("placeholder", 3)} <= fails(res))

    def test_ledger_excuses_a_c1_hit(self):
        """A C1 hit the ledger names is a WARN, not a FAIL."""
        script = HEAD + row("0.0–5.0", screen="SYNTHETIC 124 BPM LOOP")
        self.assertIn(("C1", 3), fails(self.lint(script)))
        ledger = "| synthetic 124 BPM loop | the fixture's own tempo, stable |\n"
        res = self.lint(script, claims=ledger)
        self.assertNotIn(("C1", 3), fails(res))
        self.assertTrue(any(r["check"] == "C1" and r["level"] == "WARN" for r in res))

    def test_timing(self):
        """A first beat after 0, and a gap, fail."""
        res = self.lint(HEAD + row("0.5–2.0") + row("3.0–4.0", beat="Turn (so)"))
        self.assertIn(("timing", 3), fails(res))
        self.assertIn(("timing", 4), fails(res))

    def test_no_table(self):
        """A file with no shot table fails."""
        self.assertIn(("table", 0), fails(self.lint("# Just prose\n")))

    def test_cli_exit_codes_and_line_format(self):
        """Exit 0 clean, 1 on a FAIL with file:line output, 2 with no file."""
        path = os.path.join(self.dir.name, "script.md")
        script = os.path.join(HERE, "check_script.py")

        def run(*args):
            """Run the lint as a command."""
            return subprocess.run([sys.executable, script, *args],
                                  capture_output=True, text=True, check=False)

        with open(path, "w", encoding="utf-8") as f:
            f.write(CLEAN)
        ok = run(path)
        self.assertEqual(ok.returncode, 0, ok.stdout)
        with open(path, "w", encoding="utf-8") as f:
            f.write(CLEAN + row("12.0–14.0", beat="Sign-off (so)",
                                footage="end card", screen="and then"))
        bad = run(path)
        self.assertEqual(bad.returncode, 1)
        self.assertIn(f"{path}:6: FAIL causality:", bad.stdout)
        self.assertEqual(run().returncode, 2)


if __name__ == "__main__":
    unittest.main()
