#!/usr/bin/env python3
"""Marketing media lives in a GitHub release, not in git (#939).

The videos, audio, images and PDFs under `marketing/` are about 1 GB, and
video does not compress, so they made every clone and every analysis
checkout cost that much. They are kept instead as assets of one release,
`media-archive`, which is never the Latest release. `marketing/media.json`
lists each file's path, size and SHA-256; an asset is named by its SHA-256
and extension, so a file that appears at two paths is stored once, and a
re-cut at the same path is a new asset beside the old one. Nothing is ever
deleted from the release: it is the archive `marketing/README.md` promises.

    python3 scripts/marketing-media.py fetch [PREFIX ...]

        Download every listed file (or those whose path starts with a
        PREFIX, such as marketing/reels/) to its path, and check its size
        and SHA-256 first. A file already there with the listed size and
        digest is kept; one with another is replaced. A download that does
        not match is deleted and the command exits non-zero.

    python3 scripts/marketing-media.py update [--prune]

        Hash every media file now under marketing/ into the manifest: a new
        path is added, a changed file gets its new size and digest. A listed
        file that is not on disk is kept, because an unfetched file and a
        deleted one look the same; --prune drops those, so run it only after
        a full `fetch` and after moving or retiring files.

    python3 scripts/marketing-media.py upload

        Upload each listed file the release does not yet hold, from its
        path. Needs `gh` signed in with write access. Run it after `update`
        and before pushing the manifest, or the manifest names assets that
        a fetch cannot find.

    python3 scripts/marketing-media.py check

        Exit non-zero if a media file under marketing/ is missing from the
        manifest or differs from it (what CI cannot see: run it before
        pushing).

Only the standard library is used for fetch, update and check.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
MANIFEST = REPO / "marketing" / "media.json"
MEDIA_ROOT = REPO / "marketing"
# The kinds of file kept in the release. .gitignore lists the same ones
# under marketing/, so a new file of these kinds cannot be committed by a
# plain `git add`.
EXTENSIONS = (
    ".aif", ".aiff", ".flac", ".gif", ".jpeg", ".jpg", ".m4a", ".mov", ".mp3",
    ".mp4", ".ogg", ".pdf", ".png", ".wav", ".webm", ".webp",
)
CHUNK = 1 << 20
# Scratch the marketing tools write and their .gitignore files drop: never
# listed. marketing/studio/out/<slug>/ keeps only its finished files.
SCRATCH_DIRS = {
    "node_modules", ".git", "work", ".build", ".out", ".agents", ".claude",
    "__pycache__",
}
SCRATCH_PREFIXES = ("marketing/social-kit/artifact/out/",)


def die(message: str) -> None:
    """Print `message` on stderr and exit 1."""
    print(f"marketing-media: {message}", file=sys.stderr)
    sys.exit(1)


SAFE_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]*")
SAFE_PATH = re.compile(r"marketing/(?:[A-Za-z0-9 ._()+,@-]+/)*[A-Za-z0-9 ._()+,@-]+")
SHA256 = re.compile(r"[0-9a-f]{64}")


def checked(manifest: dict) -> dict:
    """The manifest, refused if a value could leave marketing/, the repo or gh's args.

    Paths become file names, and the digest, repository and release become a
    URL and gh arguments, so each must have the shape it should.
    """
    repo = manifest.get("repo", "")
    owner, _, name = repo.partition("/")
    if not (SAFE_NAME.fullmatch(owner) and SAFE_NAME.fullmatch(name)):
        die(f"manifest: bad repo {repo!r}")
    if not SAFE_NAME.fullmatch(manifest.get("release", "")):
        die(f"manifest: bad release {manifest.get('release')!r}")
    for entry in manifest["files"]:
        path = entry.get("path", "")
        parts = path.split("/")
        if not SAFE_PATH.fullmatch(path) or ".." in parts or "." in parts:
            die(f"manifest: bad path {path!r}")
        if not path.lower().endswith(EXTENSIONS):
            die(f"manifest: {path} is not a kind of media file")
        if not SHA256.fullmatch(entry.get("sha256", "")):
            die(f"manifest: bad sha256 for {path}")
        if not isinstance(entry.get("size"), int) or entry["size"] < 0:
            die(f"manifest: bad size for {path}")
    return manifest


def load() -> dict:
    """Read the manifest and check every value in it."""
    return checked(json.loads(MANIFEST.read_text(encoding="utf-8")))


def save(manifest: dict) -> None:
    """Write the manifest back, its files sorted by path."""
    manifest["files"].sort(key=lambda f: f["path"])
    MANIFEST.write_text(json.dumps(manifest, indent=1) + "\n", encoding="utf-8")


def asset_name(entry: dict) -> str:
    """The release asset's name: the file's SHA-256 and its extension."""
    return entry["sha256"] + Path(entry["path"]).suffix.lower()


def asset_url(manifest: dict, entry: dict) -> str:
    """Where the release serves the file's asset."""
    repo, release = manifest["repo"], manifest["release"]
    return f"https://github.com/{repo}/releases/download/{release}/{asset_name(entry)}"


def open_asset(url: str):
    """Open a download, refusing anything but https."""
    if not url.startswith("https://"):
        die(f"refusing to download from {url}: only https is allowed")
    return urllib.request.urlopen(url)  # nosec B310 -- the scheme is checked above


def digest(path: Path) -> tuple[int, str]:
    """The file's size and SHA-256."""
    h = hashlib.sha256()
    size = 0
    with path.open("rb") as f:
        while block := f.read(CHUNK):
            h.update(block)
            size += len(block)
    return size, h.hexdigest()


def matches(path: Path, entry: dict) -> bool:
    """Whether the file is there with the entry's size and SHA-256."""
    if not path.is_file() or path.stat().st_size != entry["size"]:
        return False
    return digest(path)[1] == entry["sha256"]


def is_scratch(key: str) -> bool:
    """Whether a repository path is scratch a marketing tool writes."""
    if key.startswith(SCRATCH_PREFIXES):
        return True
    if key.startswith("marketing/studio/out/"):
        kept = key.endswith((".mp4", "-contact.png")) or "/picture-only/" in key
        return not kept
    return False


def media_on_disk() -> list[Path]:
    """Every media file under marketing/ that is not scratch, sorted."""
    found = []
    for root, dirs, files in os.walk(MEDIA_ROOT):
        dirs[:] = [d for d in dirs if d not in SCRATCH_DIRS]
        for name in files:
            path = Path(root) / name
            if name.lower().endswith(EXTENSIONS) and not is_scratch(rel(path)):
                found.append(path)
    return sorted(found)


def rel(path: Path) -> str:
    """The path relative to the repository, with forward slashes."""
    return path.relative_to(REPO).as_posix()


def fetch(prefixes: list[str]) -> None:
    """Download the listed files under `prefixes` (all if none) not yet in place."""
    manifest = load()
    wanted = [
        e
        for e in manifest["files"]
        if not prefixes or any(e["path"].startswith(p) for p in prefixes)
    ]
    if prefixes and not wanted:
        die(f"no listed file starts with {' or '.join(prefixes)}")
    fetched = kept = 0
    for entry in wanted:
        target = REPO / entry["path"]
        if matches(target, entry):
            kept += 1
            continue
        if target.exists():
            print(
                f"marketing-media: {entry['path']} differs from the manifest;"
                " downloading it again",
                file=sys.stderr,
            )
        target.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=target.parent, prefix=".fetch-")
        try:
            url = asset_url(manifest, entry)
            with os.fdopen(fd, "wb") as out, open_asset(url) as response:
                while block := response.read(CHUNK):
                    out.write(block)
            if not matches(Path(tmp), entry):
                die(f"{entry['path']}: the download is not the listed size and SHA-256")
            os.replace(tmp, target)
            fetched += 1
        finally:
            if os.path.exists(tmp):
                os.unlink(tmp)
    print(
        f"marketing-media: {fetched} downloaded, {kept} already in place",
        file=sys.stderr,
    )


def update(prune: bool) -> None:
    """Hash the media on disk into the manifest; drop missing files if `prune`."""
    manifest = load()
    by_path = {e["path"]: e for e in manifest["files"]}
    changed = 0
    on_disk = set()
    for path in media_on_disk():
        key = rel(path)
        on_disk.add(key)
        size, sha = digest(path)
        if by_path.get(key) != {"path": key, "size": size, "sha256": sha}:
            by_path[key] = {"path": key, "size": size, "sha256": sha}
            changed += 1
    dropped = 0
    if prune:
        for key in [k for k in by_path if k not in on_disk]:
            del by_path[key]
            dropped += 1
    manifest["files"] = list(by_path.values())
    save(manifest)
    print(
        f"marketing-media: {changed} added or changed, {dropped} dropped,"
        f" {len(by_path)} listed",
        file=sys.stderr,
    )


def release_assets(manifest: dict) -> tuple[int, set[str]]:
    """The release's id and the names of the assets it holds."""

    def gh(path: str) -> object:
        """GET a GitHub API path with gh and parse the JSON."""
        out = subprocess.run(  # skipcq: BAN-B607 -- gh from PATH, as in CI
            ["gh", "api", path], check=True, capture_output=True, text=True
        ).stdout
        return json.loads(out)

    release = gh(f"repos/{manifest['repo']}/releases/tags/{manifest['release']}")
    names: set[str] = set()
    page = 1
    while True:  # gh's --paginate can stop after the first page; page by hand.
        assets = f"repos/{manifest['repo']}/releases/{release['id']}/assets"
        batch = gh(f"{assets}?per_page=100&page={page}")
        names.update(a["name"] for a in batch)
        if len(batch) < 100:
            return release["id"], names
        page += 1


def upload() -> None:
    """Upload each listed file whose asset the release does not hold yet."""
    manifest = load()
    release_id, present = release_assets(manifest)
    todo = {}
    for entry in manifest["files"]:
        name = asset_name(entry)
        if name not in present and name not in todo:
            todo[name] = entry
    for i, (name, entry) in enumerate(todo.items(), 1):
        path = REPO / entry["path"]
        if not matches(path, entry):
            die(f"{entry['path']} is not on disk as listed; run fetch or update first")
        target = (
            f"https://uploads.github.com/repos/{manifest['repo']}"
            f"/releases/{release_id}/assets?name={name}"
        )
        subprocess.run(  # skipcq: BAN-B607 -- gh from PATH, as in CI
            [
                "gh", "api", "-X", "POST",
                "-H", "Content-Type: application/octet-stream",
                target, "--input", str(path), "--silent",
            ],
            check=True,
        )
        print(f"marketing-media: uploaded {i}/{len(todo)} {entry['path']}",
              file=sys.stderr)
    print(
        f"marketing-media: {len(todo)} uploaded,"
        f" {len(present)} were already in the release",
        file=sys.stderr,
    )


def check() -> None:
    """Fail if a media file on disk is unlisted or differs from its entry."""
    manifest = load()
    by_path = {e["path"]: e for e in manifest["files"]}
    bad = []
    for path in media_on_disk():
        entry = by_path.get(rel(path))
        if entry is None:
            bad.append(f"{rel(path)} is not in marketing/media.json")
        elif not matches(path, entry):
            bad.append(f"{rel(path)} differs from marketing/media.json")
    if bad:
        die("\n  ".join(["run `update` then `upload`:", *bad]))
    print("marketing-media: every media file on disk is listed", file=sys.stderr)


def main(argv: list[str]) -> None:
    """Run the command named in `argv`."""
    if not argv:
        die("usage: marketing-media.py fetch [PREFIX ...] | update [--prune]"
            " | upload | check")
    command, rest = argv[0], argv[1:]
    if command == "fetch":
        fetch(rest)
    elif command == "update" and rest in ([], ["--prune"]):
        update(prune=bool(rest))
    elif command == "upload" and not rest:
        upload()
    elif command == "check" and not rest:
        check()
    else:
        die(f"unknown command: {' '.join(argv)}")


if __name__ == "__main__":
    main(sys.argv[1:])
