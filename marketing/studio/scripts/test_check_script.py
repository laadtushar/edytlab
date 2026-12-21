"""Tests for check_script.py, the video-script lint: python3 -m unittest discover -s marketing/studio/scripts -p "test_*.py"."""
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_script

HEAD = "| Time | Beat | Footage | On screen | Voice | Sound |\n|---|---|---|---|---|---|\n"
CLEAN = HEAD + (
    "| 0.0–3.0 | Situation | the app, two tracks | TWO TRACKS. TWO TEMPOS. | \"Two tracks, two tempos.\" | room hum |\n"
    "| 3.0–7.5 | Annoyance (so) | both tracks together | — | \"Play them together and the kicks flam.\" then nothing | the flam |\n"
    "| 7.4–12.0 | Turn (until) | the composer | KEEP ITS PITCH | (none) | tick on send |\n"
)


class LintTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)

    def lint(self, script, claims=None, wps=None):
        path = os.path.join(self.dir.name, "script.md")
        with open(path, "w", encoding="utf-8") as f:
            f.write(script)
        if claims is not None:
            with open(os.path.join(self.dir.name, "claims.md"), "w", encoding="utf-8") as f:
                f.write(claims)
        return check_script.check_file(path, wps, None)

    def fails(self, res):
        return {(r["check"], r["line"]) for r in res if r["level"] == "FAIL"}

    def test_clean_script_has_no_fail(self):
        # A 0.1 s overlap is a dissolve; a lone em dash is an empty cell; "then nothing" is not spoken.
        self.assertEqual(self.fails(self.lint(CLEAN)), set())

    def test_pace_counts_quoted_words_against_the_window(self):
        res = self.lint(HEAD + "| 0.0–2.0 | Situation | app | HI | \"one two three four five six\" | |\n")
        self.assertIn(("pace", 3), self.fails(res))
        self.assertEqual(self.fails(self.lint(HEAD + "| 0.0–2.0 | Situation | app | HI | \"one two three four\" | |\n")), set())

    def test_calm_read_header(self):
        script = "wps: 2.2\n\n" + HEAD + "| 0.0–5.0 | Situation | app | HI | \"one two three four five six seven eight nine ten eleven twelve\" | |\n"
        self.assertTrue(any(c == "pace" for c, _ in self.fails(self.lint(script))))
        self.assertEqual(self.fails(self.lint(script, wps=2.4)), set())

    def test_screen_limits(self):
        res = self.lint(HEAD + "| 0.0–1.0 | Situation | app | A<br>B<br>C | | |\n"
                               "| 1.0–3.0 | Turn (so) | app | THIS LINE IS FAR LONGER THAN FORTY TWO CHARACTERS | | |\n")
        checks = [c for c, _ in self.fails(res)]
        self.assertIn(("screen", 3), self.fails(res))
        self.assertIn(("screen", 4), self.fails(res))
        self.assertGreaterEqual(checks.count("screen"), 2)

    def test_em_dash_in_words_on_screen(self):
        res = self.lint(HEAD + "| 0.0–3.0 | Situation | app | ONE — TWO | | |\n")
        self.assertIn(("C3", 3), self.fails(res))

    def test_and_then(self):
        res = self.lint(HEAD + "| 0.0–5.0 | Situation | app | HI | \"Load it and then play it.\" | |\n")
        self.assertIn(("causality", 3), self.fails(res))

    def test_c1_c3_and_placeholders(self):
        res = self.lint(HEAD + "| 0.0–5.0 | Situation | app | [TK] | \"Seamless, at 128 BPM.\" | |\n")
        self.assertTrue({("C1", 3), ("C3", 3), ("placeholder", 3)} <= self.fails(res))

    def test_ledger_excuses_a_c1_hit(self):
        script = HEAD + "| 0.0–5.0 | Situation | app | SYNTHETIC 124 BPM LOOP | | |\n"
        self.assertIn(("C1", 3), self.fails(self.lint(script)))
        res = self.lint(script, claims="| synthetic 124 BPM loop | the fixture's own tempo, stable |\n")
        self.assertNotIn(("C1", 3), self.fails(res))
        self.assertTrue(any(r["check"] == "C1" and r["level"] == "WARN" for r in res))

    def test_timing(self):
        res = self.lint(HEAD + "| 0.5–2.0 | Situation | app | HI | | |\n| 3.0–4.0 | Turn (so) | app | HI | | |\n")
        self.assertIn(("timing", 3), self.fails(res))
        self.assertIn(("timing", 4), self.fails(res))

    def test_no_table(self):
        self.assertIn(("table", 0), self.fails(self.lint("# Just prose\n")))

    def test_cli_exit_codes_and_line_format(self):
        path = os.path.join(self.dir.name, "script.md")
        script = os.path.join(HERE, "check_script.py")
        with open(path, "w", encoding="utf-8") as f:
            f.write(CLEAN)
        ok = subprocess.run([sys.executable, script, path], capture_output=True, text=True, check=False)
        self.assertEqual(ok.returncode, 0, ok.stdout)
        with open(path, "w", encoding="utf-8") as f:
            f.write(CLEAN + "| 12.0–14.0 | Sign-off (so) | end card | and then | | |\n")
        bad = subprocess.run([sys.executable, script, path], capture_output=True, text=True, check=False)
        self.assertEqual(bad.returncode, 1)
        self.assertIn(f"{path}:6: FAIL causality:", bad.stdout)
        usage = subprocess.run([sys.executable, script], capture_output=True, text=True, check=False)
        self.assertEqual(usage.returncode, 2)


if __name__ == "__main__":
    unittest.main()
