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


def jpeg_segment(marker: int, body: bytes) -> bytes:
    return bytes([0xFF, marker]) + struct.pack(">H", len(body) + 2) + body


JFIF = b"JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00"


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


class Jpeg(unittest.TestCase):
    def build(self, extra: bytes, tail: bytes = b"") -> bytes:
        scan = b"\x12\xff\x00\x34\xff\xd0\x56"  # stuffed 0xFF and a restart marker
        return (
            b"\xff\xd8"
            + jpeg_segment(0xE0, JFIF)
            + extra
            + jpeg_segment(0xDB, b"\x00" + b"\x01" * 64)
            + jpeg_segment(0xDA, b"\x01\x01\x00\x00\x3f\x00")
            + scan
            + jpeg_segment(0xC4, b"\x00" + b"\x00" * 16)  # a marker between scans
            + jpeg_segment(0xDA, b"\x01\x01\x00\x00\x3f\x00")
            + scan
            + b"\xff\xd9"
            + tail
        )

    def test_exif_xmp_icc_iptc_comments_and_trailing_data_are_dropped(self):
        dirty = self.build(
            jpeg_segment(0xE1, b"Exif\x00\x00II*\x00" + struct.pack("<IH", 8, 0) + SECRET)
            + jpeg_segment(0xE1, b"http://ns.adobe.com/xap/1.0/\x00" + SECRET)
            + jpeg_segment(0xE2, b"ICC_PROFILE\x00" + SECRET)
            + jpeg_segment(0xED, b"Photoshop 3.0\x00" + SECRET)
            + jpeg_segment(0xFE, SECRET),
            tail=SECRET,
        )
        clean = sim.strip(dirty)
        self.assertEqual(clean, self.build(b""))
        self.assertNotIn(SECRET, clean)

    def test_a_jfif_header_with_a_thumbnail_is_dropped(self):
        thumb = jpeg_segment(0xE0, JFIF[:12] + b"\x01\x01" + b"\x00\x00\x00")
        start = b"\xff\xd8" + thumb + jpeg_segment(0xDA, b"\x01") + b"\x00\xff\xd9"
        self.assertEqual(sim.strip(start), b"\xff\xd8" + jpeg_segment(0xDA, b"\x01") + b"\x00\xff\xd9")

    def test_the_adobe_colour_block_is_kept(self):
        adobe = jpeg_segment(0xEE, b"Adobe\x00\x64\x00\x00\x00\x00\x01")
        self.assertEqual(sim.strip(self.build(adobe)), self.build(adobe))

    def test_a_photo_turned_by_its_exif_orientation_is_refused(self):
        for order, six in ((b"II*\x00", b"\x06\x00"), (b"MM\x00*", b"\x00\x06")):
            le = order[:2] == b"II"
            pack = (lambda f, *v: struct.pack("<" + f, *v)) if le else (lambda f, *v: struct.pack(">" + f, *v))
            ifd = pack("H", 1) + pack("HHI", 0x0112, 3, 1) + six + b"\x00\x00" + pack("I", 0)
            tiff = order + pack("I", 8) + ifd
            with self.assertRaises(sim.Refused):
                sim.strip(self.build(jpeg_segment(0xE1, b"Exif\x00\x00" + tiff)))
        upright = b"II*\x00" + struct.pack("<I", 8) + struct.pack("<HHHI", 1, 0x0112, 3, 1) + b"\x01\x00\x00\x00" + struct.pack("<I", 0)
        self.assertEqual(sim.strip(self.build(jpeg_segment(0xE1, b"Exif\x00\x00" + upright))), self.build(b""))

    def test_a_damaged_exif_block_is_refused(self):
        with self.assertRaises(sim.Refused):
            sim.strip(self.build(jpeg_segment(0xE1, b"Exif\x00\x00" + SECRET)))

    def test_a_cut_off_file_is_refused(self):
        with self.assertRaises(sim.Refused):
            sim.strip(self.build(b"")[:-20])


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
        for data in (b"", b"<svg/>", b"RIFF\x00\x00\x00\x00WEBP", b"\x00\x00\x00\x18ftypmp42"):
            with self.assertRaises(sim.Refused):
                sim.strip(data)


if __name__ == "__main__":
    unittest.main()
