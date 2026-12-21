"""Tests for marketing-media.py and the manifest it keeps (#939).

Run: python3 -m unittest discover -s scripts -p "test_marketing_media.py"
"""
import hashlib
import importlib.util
import json
import re
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("marketing_media", HERE / "marketing-media.py")
mod = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(mod)
REPO = HERE.parent


class Sandbox(unittest.TestCase):
    """A repository with a marketing/ folder, a manifest and an asset folder for downloads."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name) / "repo"
        self.assets = Path(tmp.name) / "assets"
        (self.repo / "marketing").mkdir(parents=True)
        self.assets.mkdir()
        self.manifest = self.repo / "marketing" / "media.json"
        self.manifest.write_text(json.dumps({"repo": "o/r", "release": "media-archive", "files": []}))
        for name, value in {"REPO": self.repo, "MANIFEST": self.manifest, "MEDIA_ROOT": self.repo / "marketing"}.items():
            patcher = mock.patch.object(mod, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        patcher = mock.patch.object(mod, "asset_url", lambda _m, e: (self.assets / mod.asset_name(e)).as_uri())
        patcher.start()
        self.addCleanup(patcher.stop)

    def put(self, rel, data):
        path = self.repo / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return path

    def entries(self):
        return json.loads(self.manifest.read_text())["files"]

    def publish(self):
        """Copy every listed file into the asset folder, as the upload would."""
        for e in self.entries():
            (self.assets / mod.asset_name(e)).write_bytes((self.repo / e["path"]).read_bytes())


class UpdateTests(Sandbox):
    def test_lists_media_and_skips_scratch_and_other_files(self):
        self.put("marketing/reels/a.mp4", b"video")
        self.put("marketing/reels/notes.md", b"text")
        self.put("marketing/launch-video/work/scratch.wav", b"scratch")
        self.put("marketing/social-kit/artifact/out/x.png", b"generated")
        self.put("marketing/studio/out/s/s-16x9.mp4", b"kept")
        self.put("marketing/studio/out/s/still.png", b"scratch still")
        mod.update(prune=False)
        self.assertEqual([e["path"] for e in self.entries()], ["marketing/reels/a.mp4", "marketing/studio/out/s/s-16x9.mp4"])
        self.assertEqual(self.entries()[0], {"path": "marketing/reels/a.mp4", "size": 5, "sha256": hashlib.sha256(b"video").hexdigest()})

    def test_keeps_an_unfetched_file_unless_pruned(self):
        path = self.put("marketing/a.png", b"x")
        mod.update(prune=False)
        path.unlink()
        mod.update(prune=False)
        self.assertEqual(len(self.entries()), 1)
        mod.update(prune=True)
        self.assertEqual(self.entries(), [])

    def test_a_recut_gets_its_new_digest(self):
        path = self.put("marketing/a.mp4", b"one")
        mod.update(prune=False)
        path.write_bytes(b"two")
        mod.update(prune=False)
        self.assertEqual(self.entries()[0]["sha256"], hashlib.sha256(b"two").hexdigest())


class FetchTests(Sandbox):
    def test_downloads_checks_and_keeps_what_is_in_place(self):
        a = self.put("marketing/reels/a.mp4", b"aaa")
        b = self.put("marketing/b.png", b"bbb")
        mod.update(prune=False)
        self.publish()
        a.unlink()
        b.write_bytes(b"damaged")
        mod.fetch([])
        self.assertEqual(a.read_bytes(), b"aaa")
        self.assertEqual(b.read_bytes(), b"bbb")

    def test_a_prefix_fetches_only_that_folder(self):
        a = self.put("marketing/reels/a.mp4", b"aaa")
        b = self.put("marketing/b.png", b"bbb")
        mod.update(prune=False)
        self.publish()
        a.unlink()
        b.unlink()
        mod.fetch(["marketing/reels/"])
        self.assertTrue(a.exists())
        self.assertFalse(b.exists())

    def test_a_download_that_does_not_match_fails_and_leaves_nothing(self):
        a = self.put("marketing/a.mp4", b"good")
        mod.update(prune=False)
        self.publish()
        (self.assets / mod.asset_name(self.entries()[0])).write_bytes(b"evil")
        a.unlink()
        with self.assertRaises(SystemExit):
            mod.fetch([])
        self.assertEqual(list(a.parent.iterdir()), [self.manifest])


class CheckTests(Sandbox):
    def test_fails_on_an_unlisted_or_changed_file(self):
        a = self.put("marketing/a.mp4", b"one")
        mod.update(prune=False)
        mod.check()
        a.write_bytes(b"two")
        with self.assertRaises(SystemExit):
            mod.check()
        mod.update(prune=False)
        self.put("marketing/b.wav", b"new")
        with self.assertRaises(SystemExit):
            mod.check()


class TheManifest(unittest.TestCase):
    """The committed manifest and .gitignore agree with the script."""

    files = json.loads((REPO / "marketing/media.json").read_text())["files"]

    def test_is_sorted_unique_and_well_formed(self):
        paths = [f["path"] for f in self.files]
        self.assertEqual(paths, sorted(set(paths)))
        for f in self.files:
            self.assertTrue(f["path"].startswith("marketing/"), f["path"])
            self.assertTrue(f["path"].lower().endswith(mod.EXTENSIONS), f["path"])
            self.assertRegex(f["sha256"], r"^[0-9a-f]{64}$")
            self.assertGreater(f["size"], 0)

    def test_gitignore_drops_every_kind_the_script_lists(self):
        ignored = set(re.findall(r"^marketing/\*\*/\*(\.\w+)$", (REPO / ".gitignore").read_text(), re.M))
        self.assertEqual(ignored, set(mod.EXTENSIONS))

    def test_no_media_under_marketing_is_committed(self):
        tracked = subprocess.run(["git", "ls-files", "marketing"], cwd=REPO, capture_output=True, text=True, check=True)
        committed = [p for p in tracked.stdout.splitlines() if p.lower().endswith(mod.EXTENSIONS)]
        self.assertEqual(committed, [], "media goes to the media-archive release: see marketing/README.md")


if __name__ == "__main__":
    unittest.main()
