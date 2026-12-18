#!/usr/bin/env python3
"""Pack the standalone `edytlab-mcp` release asset (ADR 0010, stage 5).

    package-mcp-archive.py <binary> <platform> <version> <outdir>

<binary> is the built `edytlab-mcp` (or `edytlab-mcp.exe`), <platform> the
release matrix leg's name (macos-universal, windows-x86_64, linux-x86_64) and
<version> the release tag without its `v`. It writes
`<outdir>/edytlab-mcp-<version>-<platform>.tar.gz` (`.zip` for a Windows
platform) holding the binary under its plain name, with the executable bit set
in a tar, and the repository's LICENSE. It prints the archive's path, and only
that, on stdout.

Python rather than shell so the same code makes the zip and the tarball on all
three runners, the way scripts/fetch-ml-runtime.sh unpacks. Run it with `-I`.
"""

import os
import re
import sys
import tarfile
import zipfile

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PLATFORM = re.compile(r"^[a-z0-9]+(?:-[a-z0-9_]+)+$")
VERSION = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.]+)?$")


def die(message):
    sys.exit("package-mcp-archive: " + message)


def main(argv):
    if len(argv) != 4:
        die("usage: package-mcp-archive.py <binary> <platform> <version> <outdir>")
    binary, platform, version, outdir = argv
    if not os.path.isfile(binary):
        die("%s is not a file" % binary)
    if not PLATFORM.match(platform):
        die("platform %r is not a leg name such as linux-x86_64" % platform)
    version = version[1:] if version.startswith("v") else version
    if not VERSION.match(version):
        die("version %r is not <major>.<minor>.<patch>[-suffix]" % version)
    licence = os.path.join(REPO, "LICENSE")
    if not os.path.isfile(licence):
        die("no LICENSE at %s" % licence)

    windows = platform.startswith("windows")
    inner = "edytlab-mcp.exe" if windows else "edytlab-mcp"
    base = "edytlab-mcp-%s-%s" % (version, platform)
    os.makedirs(outdir, exist_ok=True)
    out = os.path.join(outdir, base + (".zip" if windows else ".tar.gz"))

    if windows:
        with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
            z.write(binary, inner)
            z.write(licence, "LICENSE")
    else:
        with tarfile.open(out, "w:gz") as t:
            for source, name, mode in ((binary, inner, 0o755), (licence, "LICENSE", 0o644)):
                info = t.gettarinfo(source, name)
                info.mode, info.uid, info.gid, info.uname, info.gname = mode, 0, 0, "", ""
                with open(source, "rb") as f:
                    t.addfile(info, f)
    # Forward slashes: bash, Python and upload-artifact all take them on Windows.
    print(out.replace(os.sep, "/"))


if __name__ == "__main__":
    main(sys.argv[1:])
