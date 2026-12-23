#!/usr/bin/env python3
"""Copy a PNG, JPEG or GIF without its metadata, for PR evidence.

    python3 scripts/strip-image-metadata.py IN OUT

Used by .github/workflows/pr-evidence.yml before a screenshot is published.
Standard library only, because GitHub's Ubuntu runner images list no
image tool (ffmpeg, ImageMagick and exiftool are absent from
actions/runner-images' Ubuntu 24.04 and 26.04 software lists).

The pixels are never decoded or re-encoded: the file is rewritten block by
block, keeping only what drawing it needs.

- PNG: IHDR, PLTE, tRNS, IDAT, IEND, and APNG's acTL, fcTL, fdAT. Text
  chunks (tEXt, zTXt, iTXt, which carry XMP), eXIf, tIME, iCCP and every
  other ancillary chunk are dropped.
- JPEG: every APPn segment except a plain JFIF APP0 with no thumbnail and
  Adobe's APP14 colour-transform block (APP1 is EXIF and XMP, APP2 ICC,
  APP13 IPTC) and every COM segment are dropped, and so is anything after
  the end-of-image marker. A JPEG whose EXIF orientation turns it is
  refused, since without that tag it would show turned.
- GIF: comment and plain-text extensions and every application extension
  except the animation loop (NETSCAPE2.0, ANIMEXTS1.0) are dropped, and so
  is anything after the trailer.

A file it cannot parse is refused (exit 1), never passed through.
"""

import struct
import sys
import zlib

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
PNG_KEEP = {b"IHDR", b"PLTE", b"tRNS", b"IDAT", b"IEND", b"acTL", b"fcTL", b"fdAT"}
GIF_LOOP_APPS = {b"NETSCAPE2.0", b"ANIMEXTS1.0"}


class Refused(Exception):
    pass


def need(cond: bool, why: str) -> None:
    if not cond:
        raise Refused(why)


def strip_png(data: bytes) -> bytes:
    need(data.startswith(PNG_SIGNATURE), "not a PNG")
    out = [PNG_SIGNATURE]
    pos = len(PNG_SIGNATURE)
    first = True
    while True:
        need(pos + 8 <= len(data), "PNG ends inside a chunk header")
        (length,) = struct.unpack(">I", data[pos : pos + 4])
        kind = data[pos + 4 : pos + 8]
        end = pos + 12 + length
        need(end <= len(data), "PNG ends inside a chunk")
        body = data[pos + 8 : pos + 8 + length]
        (crc,) = struct.unpack(">I", data[pos + 8 + length : end])
        need(zlib.crc32(kind + body) & 0xFFFFFFFF == crc, "PNG chunk with a bad CRC")
        need(not first or kind == b"IHDR", "PNG does not start with IHDR")
        first = False
        if kind in PNG_KEEP:
            out.append(data[pos:end])
        pos = end
        if kind == b"IEND":
            return b"".join(out)


def strip_jpeg(data: bytes) -> bytes:
    need(data[:2] == b"\xff\xd8", "not a JPEG")
    out = [b"\xff\xd8"]
    pos = 2
    while True:
        need(pos + 2 <= len(data) and data[pos] == 0xFF, "JPEG marker expected")
        marker = data[pos + 1]
        if marker == 0xFF:  # fill byte
            pos += 1
            continue
        if marker == 0xD9:  # end of image: drop whatever follows
            out.append(b"\xff\xd9")
            return b"".join(out)
        if 0xD0 <= marker <= 0xD7 or marker == 0x01:  # no length
            out.append(data[pos : pos + 2])
            pos += 2
            continue
        need(pos + 4 <= len(data), "JPEG ends inside a segment header")
        (length,) = struct.unpack(">H", data[pos + 2 : pos + 4])
        need(length >= 2, "JPEG segment too short")
        end = pos + 2 + length
        need(end <= len(data), "JPEG ends inside a segment")
        segment = data[pos:end]
        is_app = 0xE0 <= marker <= 0xEF
        plain_jfif = marker == 0xE0 and length == 16 and segment[4:9] == b"JFIF\x00" and segment[16:18] == b"\x00\x00"
        # Adobe's APP14 says how to read RGB and CMYK pictures' colours; its
        # 12 bytes hold nothing else, so it stays.
        adobe = marker == 0xEE and length == 14 and segment[4:9] == b"Adobe"
        if marker == 0xE1 and segment[4:10] == b"Exif\x00\x00":
            need(exif_orientation(segment[10:]) in (None, 1),
                 "JPEG turned by its EXIF orientation; save it upright first")
        if (is_app and not (plain_jfif or adobe)) or marker == 0xFE:
            pos = end
            continue
        out.append(segment)
        pos = end
        if marker == 0xDA:  # start of scan: copy entropy-coded data to the next marker
            scan = pos
            while True:
                need(pos + 1 < len(data), "JPEG ends inside scan data")
                if data[pos] == 0xFF and data[pos + 1] != 0x00 and not 0xD0 <= data[pos + 1] <= 0xD7:
                    break
                pos += 1
            out.append(data[scan:pos])


def exif_orientation(tiff: bytes):
    """The Orientation tag (0x0112) of an EXIF block's first IFD, or None."""
    order = {b"II": "<", b"MM": ">"}.get(tiff[:2])
    need(order is not None and len(tiff) >= 8, "JPEG with a damaged EXIF block")
    (ifd,) = struct.unpack(order + "I", tiff[4:8])
    need(ifd + 2 <= len(tiff), "JPEG with a damaged EXIF block")
    (count,) = struct.unpack(order + "H", tiff[ifd : ifd + 2])
    for i in range(count):
        entry = ifd + 2 + 12 * i
        need(entry + 12 <= len(tiff), "JPEG with a damaged EXIF block")
        tag, kind = struct.unpack(order + "HH", tiff[entry : entry + 4])
        if tag == 0x0112:
            need(kind == 3, "JPEG with a damaged EXIF orientation")
            return struct.unpack(order + "H", tiff[entry + 8 : entry + 10])[0]
    return None


def gif_sub_blocks(data: bytes, pos: int) -> int:
    """Return the position after a run of sub-blocks ending in a 0 block."""
    while True:
        need(pos < len(data), "GIF ends inside sub-blocks")
        size = data[pos]
        pos += 1 + size
        if size == 0:
            need(pos <= len(data), "GIF ends inside sub-blocks")
            return pos


def strip_gif(data: bytes) -> bytes:
    need(data[:6] in (b"GIF87a", b"GIF89a"), "not a GIF")
    need(len(data) >= 13, "GIF too short")
    flags = data[10]
    pos = 13 + (3 * 2 ** ((flags & 7) + 1) if flags & 0x80 else 0)
    out = [data[:pos]]
    while True:
        need(pos < len(data), "GIF ends before its trailer")
        block = data[pos]
        if block == 0x3B:  # trailer: drop whatever follows
            out.append(b"\x3b")
            return b"".join(out)
        if block == 0x2C:  # image descriptor, local table, LZW size, data
            need(pos + 10 <= len(data), "GIF ends inside an image descriptor")
            local = data[pos + 9]
            start = pos
            pos += 10 + (3 * 2 ** ((local & 7) + 1) if local & 0x80 else 0)
            pos = gif_sub_blocks(data, pos + 1)
            out.append(data[start:pos])
            continue
        need(block == 0x21 and pos + 2 <= len(data), "unknown GIF block")
        label = data[pos + 1]
        start = pos
        end = gif_sub_blocks(data, pos + 2)
        keep = label == 0xF9  # graphic control: frame delay, transparency
        if label == 0xFF:
            app = data[pos + 3 : pos + 3 + data[pos + 2]] if pos + 3 <= len(data) else b""
            keep = app in GIF_LOOP_APPS
        if keep:
            out.append(data[start:end])
        pos = end


def strip(data: bytes) -> bytes:
    if data.startswith(PNG_SIGNATURE):
        return strip_png(data)
    if data[:2] == b"\xff\xd8":
        return strip_jpeg(data)
    if data[:6] in (b"GIF87a", b"GIF89a"):
        return strip_gif(data)
    raise Refused("not a PNG, JPEG or GIF")


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__.split("\n\n")[1].strip(), file=sys.stderr)
        return 2
    with open(argv[1], "rb") as f:
        data = f.read()
    try:
        clean = strip(data)
    except Refused as e:
        print(f"strip-image-metadata: {argv[1]}: refused: {e}", file=sys.stderr)
        return 1
    with open(argv[2], "wb") as f:
        f.write(clean)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
