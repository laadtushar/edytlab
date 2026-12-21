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
SPEC = importlib.util.spec_from_file_location(
    "marketing_media", HERE / "marketing-media.py"
)
mod = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(mod)
REPO = HERE.parent


class Sandbox:
    """Mixin: a repository with marketing/, a manifest and a folder of assets."""

    def setUp(self):
        """Point the script at a temporary repository and serve assets from disk."""
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name) / "repo"
        self.assets = Path(tmp.name) / "assets"
        (self.repo / "marketing").mkdir(parents=True)
        self.assets.mkdir()
        self.manifest = self.repo / "marketing" / "media.json"
        empty = {"repo": "o/r", "release": "media-archive", "files": []}
        self.manifest.write_text(json.dumps(empty))
        patches = {
            "REPO": self.repo,
            "MANIFEST": self.manifest,
            "MEDIA_ROOT": self.repo / "marketing",
            "asset_url": lambda _m, e: str(self.assets / mod.asset_name(e)),
            "open_asset": lambda path: open(path, "rb"),
        }
        for name, value in patches.items():
            patcher = mock.patch.object(mod, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def put(self, rel, data):
        """Write `data` at a repository path and return it."""
        path = self.repo / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return path

    def entries(self):
        """The manifest's file entries."""
        return json.loads(self.manifest.read_text())["files"]

    def publish(self):
        """Copy every listed file into the asset folder, as the upload would."""
        for e in self.entries():
            data = (self.repo / e["path"]).read_bytes()
            (self.assets / mod.asset_name(e)).write_bytes(data)


class UpdateTests(Sandbox, unittest.TestCase):
    """update: what it lists, keeps and drops."""

    def test_lists_media_and_skips_scratch_and_other_files(self):
        """Media is listed; scratch folders and other kinds of file are not."""
        self.put("marketing/reels/a.mp4", b"video")
        self.put("marketing/reels/notes.md", b"text")
        self.put("marketing/launch-video/work/scratch.wav", b"scratch")
        self.put("marketing/social-kit/artifact/out/x.png", b"generated")
        self.put("marketing/studio/out/s/s-16x9.mp4", b"kept")
        self.put("marketing/studio/out/s/still.png", b"scratch still")
        mod.update(prune=False)
        paths = [e["path"] for e in self.entries()]
        self.assertEqual(
            paths, ["marketing/reels/a.mp4", "marketing/studio/out/s/s-16x9.mp4"]
        )
        sha = hashlib.sha256(b"video").hexdigest()
        self.assertEqual(
            self.entries()[0],
            {"path": "marketing/reels/a.mp4", "size": 5, "sha256": sha},
        )

    def test_keeps_an_unfetched_file_unless_pruned(self):
        """A listed file missing from disk stays listed until --prune."""
        path = self.put("marketing/a.png", b"x")
        mod.update(prune=False)
        path.unlink()
        mod.update(prune=False)
        self.assertEqual(len(self.entries()), 1)
        mod.update(prune=True)
        self.assertEqual(self.entries(), [])

    def test_a_recut_gets_its_new_digest(self):
        """A changed file at the same path gets its new SHA-256."""
        path = self.put("marketing/a.mp4", b"one")
        mod.update(prune=False)
        path.write_bytes(b"two")
        mod.update(prune=False)
        sha = hashlib.sha256(b"two").hexdigest()
        self.assertEqual(self.entries()[0]["sha256"], sha)


class FetchTests(Sandbox, unittest.TestCase):
    """fetch: downloads, checks, and leaves nothing bad behind."""

    def test_downloads_checks_and_keeps_what_is_in_place(self):
        """A missing file and a damaged one are both downloaded and checked."""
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
        """A prefix limits the download to the paths under it."""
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
        """A download with the wrong digest exits non-zero and leaves no file."""
        a = self.put("marketing/a.mp4", b"good")
        mod.update(prune=False)
        self.publish()
        (self.assets / mod.asset_name(self.entries()[0])).write_bytes(b"evil")
        a.unlink()
        with self.assertRaises(SystemExit):
            mod.fetch([])
        self.assertEqual(list(a.parent.iterdir()), [self.manifest])


class CheckTests(Sandbox, unittest.TestCase):
    """check: every media file on disk must be listed as it is."""

    def test_fails_on_an_unlisted_or_changed_file(self):
        """A changed file fails, and so does a new unlisted one."""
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
        """Paths are sorted and unique, under marketing/, of a listed kind, hashed."""
        paths = [f["path"] for f in self.files]
        self.assertEqual(paths, sorted(set(paths)))
        for f in self.files:
            self.assertTrue(f["path"].startswith("marketing/"), f["path"])
            self.assertTrue(f["path"].lower().endswith(mod.EXTENSIONS), f["path"])
            self.assertRegex(f["sha256"], r"^[0-9a-f]{64}$")
            self.assertGreater(f["size"], 0)

    def test_gitignore_drops_every_kind_the_script_lists(self):
        """.gitignore drops exactly the extensions the script treats as media."""
        text = (REPO / ".gitignore").read_text()
        ignored = set(re.findall(r"^marketing/\*\*/\*(\.\w+)$", text, re.M))
        self.assertEqual(ignored, set(mod.EXTENSIONS))

    def test_no_media_under_marketing_is_committed(self):
        """No media file under marketing/ is in git: it belongs in the release."""
        tracked = subprocess.run(  # skipcq: BAN-B607 -- git from PATH
            ["git", "ls-files", "marketing"],
            cwd=REPO, capture_output=True, text=True, check=True,
        ).stdout.splitlines()
        committed = [p for p in tracked if p.lower().endswith(mod.EXTENSIONS)]
        self.assertEqual(committed, [], "media belongs in the release")


class Checked(unittest.TestCase):
    """checked() refuses a manifest value that could escape or inject."""

    @staticmethod
    def manifest(**entry):
        """A one-file manifest with `entry`'s fields overriding a good entry."""
        good = {"path": "marketing/a.mp4", "size": 1, "sha256": "0" * 64}
        return {"repo": "o/r", "release": "media-archive", "files": [good | entry]}

    def test_accepts_a_good_entry(self):
        """A plain path under marketing/ with a hex digest passes."""
        mod.checked(self.manifest())

    def test_refuses_bad_values(self):
        """Traversal, an absolute path, a stray kind, a bad digest or size fail."""
        for bad in (
            {"path": "marketing/../etc/a.mp4"},
            {"path": "/etc/a.mp4"},
            {"path": "marketing/a.sh"},
            {"sha256": "--input=/etc/passwd"},
            {"size": -1},
        ):
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                mod.checked(self.manifest(**bad))
        for repo in ("o/r/x", "-X/r", "o"):
            with self.subTest(repo=repo), self.assertRaises(SystemExit):
                mod.checked(self.manifest() | {"repo": repo})


class OpenAsset(unittest.TestCase):
    """open_asset refuses every scheme but https."""

    def test_refuses_file_and_http(self):
        """file:// and http:// exit before anything is opened."""
        for url in ("file:///etc/passwd", "http://example.com/a.mp4"):
            with self.assertRaises(SystemExit):
                mod.open_asset(url)


if __name__ == "__main__":
    unittest.main()
