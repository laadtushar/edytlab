"""Tests for scripts/strip-image-metadata.py (PR evidence, pr-evidence.yml)."""

import importlib.util
import struct
import unittest
import zlib
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "strip_image_metadata", Path(__file__).with_name("strip-image-metadata.py")
)
sim = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sim)

SECRET = b"secret-name"


def png_chunk(kind: bytes, body: bytes) -> bytes:
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)


def png(extra: list) -> bytes:
    raw = b"".join(b"\x00" + b"\xff\x00\x00" * 2 for _ in range(2))
    return (
        sim.PNG_SIGNATURE
        + png_chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 8, 2, 0, 0, 0))
        + b"".join(extra)
        + png_chunk(b"IDAT", zlib.compress(raw))
        + png_chunk(b"IEND", b"")
    )


def gif(blocks: bytes) -> bytes:
    header = b"GIF89a" + struct.pack("<HHBBB", 1, 1, 0x80, 0, 0) + b"\x00\x00\x00\xff\xff\xff"
    return header + blocks + b"\x3b"


def gif_frame() -> bytes:
    gce = b"\x21\xf9\x04\x00\x0a\x00\x00\x00"
    image = b"\x2c" + struct.pack("<HHHHB", 0, 0, 1, 1, 0) + b"\x02\x02\x44\x01\x00"
    return gce + image


def gif_ext(label: int, payload: bytes) -> bytes:
    return bytes([0x21, label, len(payload)]) + payload + b"\x00"


class Png(unittest.TestCase):
    def test_text_exif_time_and_icc_are_dropped_and_pixels_kept(self):
        dirty = png(
            [
                png_chunk(b"tEXt", b"Author\x00" + SECRET),
                png_chunk(b"iTXt", b"XML:com.adobe.xmp\x00\x00\x00\x00\x00<x>" + SECRET + b"</x>"),
                png_chunk(b"zTXt", b"Comment\x00\x00" + zlib.compress(SECRET)),
                png_chunk(b"eXIf", b"MM\x00*" + SECRET),
                png_chunk(b"tIME", b"\x07\xea\x0c\x17\x08\x00\x00"),
                png_chunk(b"iCCP", b"profile\x00\x00" + zlib.compress(SECRET)),
            ]
        )
        clean = sim.strip(dirty)
        self.assertEqual(clean, png([]))
        self.assertNotIn(SECRET, clean)
        self.assertNotIn(zlib.compress(SECRET), clean)

    def test_apng_animation_chunks_are_kept(self):
        anim = [png_chunk(b"acTL", struct.pack(">II", 2, 0)), png_chunk(b"fcTL", b"\x00" * 26)]
        self.assertEqual(sim.strip(png(anim)), png(anim))

    def test_a_bad_crc_is_refused(self):
        bad = bytearray(png([]))
        bad[30] ^= 0xFF
        with self.assertRaises(sim.Refused):
            sim.strip(bytes(bad))


class Gif(unittest.TestCase):
    def test_comments_xmp_and_trailing_data_are_dropped_and_the_loop_kept(self):
        loop = gif_ext(0xFF, b"NETSCAPE2.0")[:-1] + b"\x03\x01\x00\x00\x00"
        frames = gif_frame() + gif_frame()
        dirty = gif(
            loop
            + gif_ext(0xFE, SECRET)
            + gif_ext(0xFF, b"XMP DataXMP")[:-1] + bytes([len(SECRET)]) + SECRET + b"\x00"
            + gif_ext(0x01, b"\x00" * 12)[:-1] + bytes([len(SECRET)]) + SECRET + b"\x00"
            + frames
        ) + SECRET
        clean = sim.strip(dirty)
        self.assertEqual(clean, gif(loop + frames))
        self.assertNotIn(SECRET, clean)

    def test_a_gif_without_its_trailer_is_refused(self):
        with self.assertRaises(sim.Refused):
            sim.strip(gif(gif_frame())[:-1])


class Other(unittest.TestCase):
    def test_anything_else_is_refused(self):
        for data in (b"", b"\xff\xd8\xff\xe0\x00\x10JFIF\x00", b"<svg/>", b"RIFF\x00\x00\x00\x00WEBP", b"\x00\x00\x00\x18ftypmp42"):
            with self.assertRaises(sim.Refused):
                sim.strip(data)


if __name__ == "__main__":
    unittest.main()
