# Decode fixtures

A short synthetic sine tone in each format the decoder opens (M4A/AAC only where
the operating system decodes it), plus Opus files of layouts it refuses, an MP3
with a LAME tag and a Vorbis square wave that decodes past full scale. They are
made here from `aevalsrc`, so there is no recording and no third-party audio in
them. They are the project's own work, dedicated
to the public domain under CC0 1.0.

Made with `ffmpeg 6.1.1` (Ubuntu 24.04 package `6.1.1-3ubuntu5`) from this
directory. `-map_metadata -1` and the bit-exact flags keep the encoder's name
and version out of the files. The amplitude is 0.5 in every file; where a
file has two channels the left is 440 Hz and the right is 880 Hz.

```sh
# Ogg Vorbis, mono 44.1 kHz, and stereo 48 kHz (libvorbis, quality 4)
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=44100:d=0.5" -c:a libvorbis -q:a 4 -map_metadata -1 -fflags +bitexact -flags:a +bitexact tone_440_mono_44100.ogg
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*880*t):s=48000:d=0.5:c=stereo" -c:a libvorbis -q:a 4 -map_metadata -1 -fflags +bitexact -flags:a +bitexact tones_440_880_stereo_48000.ogg

# AIFF, 16-bit mono 44.1 kHz, and 24-bit stereo 48 kHz (big-endian PCM)
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=44100:d=0.5" -c:a pcm_s16be -map_metadata -1 -fflags +bitexact tone_440_mono_44100_s16.aiff
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*880*t):s=48000:d=0.5:c=stereo" -c:a pcm_s24be -map_metadata -1 -fflags +bitexact tones_440_880_stereo_48000_s24.aiff

# FLAC, 16-bit mono 44.1 kHz
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=44100:d=0.5" -c:a flac -sample_fmt s16 -compression_level 8 -map_metadata -1 -fflags +bitexact -flags:a +bitexact tone_440_mono_44100.flac

# Opus in Ogg (tests/opus.rs): mono 0.5 s, and stereo 0.97 s (not a whole
# number of 20 ms packets, so the end trim cuts the last one). libopus, ffmpeg's
# default pre-skip of 312 frames.
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=48000:d=0.5" -c:a libopus -b:a 32k -map_metadata -1 -fflags +bitexact -flags:a +bitexact tone_440_mono_48000.opus
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*880*t):s=48000:d=0.97:c=stereo" -c:a libopus -b:a 48k -map_metadata -1 -fflags +bitexact -flags:a +bitexact tones_440_880_stereo_48000.opus

# Opus the decoder refuses by name (tests/opus.rs): 5.1 surround (mapping
# family 1, 6 channels), and two discrete channels (mapping family 255)
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*550*t)|0.5*sin(2*PI*660*t)|0.5*sin(2*PI*770*t)|0.5*sin(2*PI*880*t)|0.5*sin(2*PI*990*t):s=48000:d=0.1:c=5.1" -c:a libopus -b:a 96k -mapping_family 1 -map_metadata -1 -fflags +bitexact -flags:a +bitexact tones_surround_6ch_48000.opus
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*880*t):s=48000:d=0.1:c=stereo" -c:a libopus -b:a 48k -mapping_family 255 -map_metadata -1 -fflags +bitexact -flags:a +bitexact tones_discrete_2ch_48000.opus


# MP3 with a LAME tag (libmp3lame, 64 kbps), whose encoder delay and padding
# a gapless decoder would trim (tests/pinned_output.rs: they are kept).
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=44100:d=0.5" -c:a libmp3lame -b:a 64k -map_metadata -1 -fflags +bitexact -flags:a +bitexact tone_440_mono_44100.mp3

# Ogg Vorbis of a square wave just under full scale, which decodes past it
# (tests/pinned_output.rs: the decode is clamped to full scale).
ffmpeg -y -f lavfi -i "aevalsrc=0.98*sgn(sin(2*PI*220*t)):s=44100:d=0.3" -c:a libvorbis -q:a 4 -map_metadata -1 -fflags +bitexact -flags:a +bitexact square_220_full_scale_mono_44100.ogg

# AAC-LC in M4A (ffmpeg's native `aac` encoder), mono 44.1 kHz and stereo 48 kHz.
# Decoded by the operating system on macOS and Windows (tests/formats.rs); refused
# on Linux, which has no system decoder (tests/unsupported.rs). ffmpeg has no
# HE-AAC encoder (`libfdk_aac` is not built into the Ubuntu package), so the
# HE-AAC fixtures below come from macOS's `afconvert`. The stereo file uses `-aac_coder fast -aac_pns 0`: with the
# default coder this two-tone signal decodes with peaks of 0.71 and 0.78 (ffmpeg's
# own decoder and Media Foundation read it alike), past the 0.1 level tolerance.
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=44100:d=0.5" -c:a aac -b:a 64k -map_metadata -1 -fflags +bitexact -flags:a +bitexact tone_440_mono_44100.m4a
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*880*t):s=48000:d=0.5:c=stereo" -c:a aac -b:a 96k -aac_coder fast -aac_pns 0 -map_metadata -1 -fflags +bitexact -flags:a +bitexact tones_440_880_stereo_48000.m4a

# The same stereo signal, 1 s long, with its edit list moved 0.25 s later (#867):
# media time 1,024 + 12,000, edit and movie duration 750 ms. It is a file whose
# edit list skips audio, more than the decoder's usual cut. ffmpeg writes no such
# file, so the three boxes are patched in place.
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*880*t):s=48000:d=1:c=stereo" -c:a aac -b:a 96k -aac_coder fast -aac_pns 0 -map_metadata -1 -fflags +bitexact -flags:a +bitexact long.m4a
python3 - long.m4a tones_440_880_stereo_48000_long_edit.m4a <<'PY'
import struct, sys
d = bytearray(open(sys.argv[1], "rb").read())
def walk(o, e):
    while o < e:
        size, kind = struct.unpack(">I4s", d[o:o + 8])
        if kind in (b"moov", b"trak", b"edts"):
            walk(o + 8, o + size)
        elif kind == b"mvhd":  # version 0: duration at 24, in ms
            d[o + 24:o + 28] = struct.pack(">I", struct.unpack(">I", d[o + 24:o + 28])[0] - 250)
        elif kind == b"tkhd":  # version 0: duration at 28, in ms
            d[o + 28:o + 32] = struct.pack(">I", struct.unpack(">I", d[o + 28:o + 32])[0] - 250)
        elif kind == b"elst":  # one version-0 entry: duration (ms), media time (frames)
            seg, media = struct.unpack(">Ii", d[o + 16:o + 24])
            d[o + 16:o + 24] = struct.pack(">Ii", seg - 250, media + 12_000)
        o += size
walk(0, len(d))
open(sys.argv[2], "wb").write(d)
PY
rm long.m4a

# ALAC in M4A (#867), decoded in the app on every platform (tests/alac.rs). Each
# is made from a WAV of the same signal (`alac_source_*.wav`, the PCM the test
# compares against bit for bit); 16- and 24-bit, mono 44.1 kHz and stereo 48 kHz.
M='aevalsrc=0.5*sin(2*PI*440*t):s=44100:d=0.5'
S='aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*880*t):s=48000:d=0.5:c=stereo'
F='-map_metadata -1 -fflags +bitexact -flags:a +bitexact'
ffmpeg -y -f lavfi -i "$M" -c:a pcm_s16le $F alac_source_16_mono_44100.wav
ffmpeg -y -f lavfi -i "$S" -c:a pcm_s16le $F alac_source_16_stereo_48000.wav
ffmpeg -y -f lavfi -i "$M" -c:a pcm_s24le $F alac_source_24_mono_44100.wav
ffmpeg -y -f lavfi -i "$S" -c:a pcm_s24le $F alac_source_24_stereo_48000.wav
for n in 16_mono_44100 16_stereo_48000 24_mono_44100 24_stereo_48000; do ffmpeg -y -i alac_source_$n.wav -c:a alac $F alac_$n.m4a; done
```

The encoded properties are what the tests assert (`tests/formats.rs`; the last
two rows, `tests/pinned_output.rs`, which also pins every file's exact samples):

| File | Rate | Channels | Tones | Length |
|---|---|---|---|---|
| `tone_440_mono_44100.ogg` | 44,100 | 1 | 440 Hz | 0.5 s, plus up to 0.06 s of codec padding |
| `tones_440_880_stereo_48000.ogg` | 48,000 | 2 | 440 / 880 Hz | same |
| `tone_440_mono_44100_s16.aiff` | 44,100 | 1 | 440 Hz | exactly 22,050 frames, each sample within 1.5 LSB |
| `tones_440_880_stereo_48000_s24.aiff` | 48,000 | 2 | 440 / 880 Hz | exactly 24,000 frames, each sample within 1e-4 |
| `tone_440_mono_44100.flac` | 44,100 | 1 | 440 Hz | exactly 22,050 frames, each sample within 1.5 LSB |
| `tone_440_mono_48000.opus` | 48,000 | 1 | 440 Hz | exactly 24,000 frames (`ffprobe` `duration_ts` 24,312 less 312 pre-skip) |
| `tones_440_880_stereo_48000.opus` | 48,000 | 2 | 440 / 880 Hz | exactly 46,560 frames (`duration_ts` 46,872 less 312), the last packet trimmed |
| `tone_440_mono_44100.m4a` | 44,100 | 1 | 440 Hz | exactly 22,050 frames on macOS and Windows (the edit list: 1,024 frames of priming skipped, `ffprobe` `duration_ts` 22,050) |
| `tones_440_880_stereo_48000.m4a` | 48,000 | 2 | 440 / 880 Hz | exactly 24,000 frames (`duration_ts` 24,000) |
| `alac_{16,24}_{mono_44100,stereo_48000}.m4a` | 44,100 / 48,000 | 1 / 2 | 440 / 880 Hz | exactly 22,050 / 24,000 frames, bit for bit the `alac_source_*.wav` PCM |
| `tone_440_mono_44100.mp3` | 44,100 | 1 | 440 Hz | 24,192 frames (21 MPEG frames of 1,152): the 22,050 encoded with the LAME tag's delay and padding kept |
| `square_220_full_scale_mono_44100.ogg` | 44,100 | 1 | 220 Hz square | 13,312 frames, clamped to full scale |

Measured: the mono Vorbis decodes to 22,080 frames (30 more than encoded,
0.7 ms) and the stereo one to 24,256 (256 more, 5.3 ms); the tolerance is
60 ms. The frequency of each channel is found to within 2 Hz.

## Valid bits narrower than the container (tests/stream_reader.rs)

Two WAVs whose `WAVE_FORMAT_EXTENSIBLE` header says fewer valid bits than
the container holds, with the samples where the format puts them: at the top
of each container, the bits below zero. Each comes with the same audio in a
container its valid bits fill (`*_ref.wav`). The samples of the narrow files
were placed by ffmpeg and by SoX, which put audio of a lower bit depth into a
wider container that way; neither writes the narrower valid-bits figure, so it
is set afterwards with the Python below, which changes those two bytes and
nothing else.

ffmpeg 6.1.1 (as above), and SoX 14.4.2 (Ubuntu 24.04 package `sox`), from
this directory. `-D` turns off SoX's dither, which is random, so the files are
the same on every run.

```sh
# 24-bit stereo 48 kHz, then the same samples in 32-bit containers (ffmpeg)
ffmpeg -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*880*t):s=48000:d=0.1:c=stereo" -c:a pcm_s24le -map_metadata -1 -fflags +bitexact -flags:a +bitexact wav_24_in_32_ffmpeg_ref.wav
ffmpeg -y -i wav_24_in_32_ffmpeg_ref.wav -c:a pcm_s32le -map_metadata -1 -fflags +bitexact -flags:a +bitexact wav_24_in_32_ffmpeg.wav

# 16-bit stereo 44.1 kHz, then the same samples in 24-bit containers (SoX)
sox -D -n -r 44100 -b 16 wav_16_in_24_sox_ref.wav synth 0.1 sine 440 sine 880 channels 2 vol 0.5
sox -D wav_16_in_24_sox_ref.wav -b 24 wav_16_in_24_sox.wav

# Set wValidBitsPerSample (offset 26 into the fmt chunk) to 24 and to 16
python3 - <<'PY'
import struct
for name, valid in [("wav_24_in_32_ffmpeg.wav", 24), ("wav_16_in_24_sox.wav", 16)]:
    b = bytearray(open(name, "rb").read())
    i = b.index(b"fmt ")
    assert struct.unpack("<H", b[i + 8:i + 10])[0] == 0xFFFE
    b[i + 26:i + 28] = struct.pack("<H", valid)
    open(name, "wb").write(b)
PY
```

libsndfile 1.2.2 reads each narrow file as exactly its `*_ref.wav`. SoX 14.4.2
refuses them ("WAVE file fmt with padded samples is not supported yet"), and
ffmpeg 6.1.1 opens the 24-in-32 one as `pcm_f24le`, so neither is a check.

## HE-AAC (made with macOS `afconvert`, #867)

`he_aac_v1_stereo_44100.m4a`, `he_aac_v1_mono_48000.m4a` and
`he_aac_v2_stereo_44100.m4a` were made on a GitHub `macos-15` runner (macOS
15.8.3, build 24H241) on 1 January 2027, because neither ffmpeg's Ubuntu build nor
Windows has an HE-AAC encoder. Each is 1.5 s of the signal `he_aac_macos::write_wav`
in `tests/formats.rs` writes: 16-bit, channel c at 440×(c+1) Hz, amplitude 0.5.
`afconvert`'s output is not byte-identical from run to run, so regenerating gives
new files that decode the same.

```sh
python3 - <<'PY'
import math, struct, wave
def write(name, rate, ch):
    w = wave.open(name, "wb"); w.setnchannels(ch); w.setsampwidth(2); w.setframerate(rate)
    frames = bytearray()
    for i in range(int(rate * 1.5)):
        for c in range(ch):
            x = 0.5 * math.sin(2 * math.pi * 440.0 * (c + 1) * i / rate)
            frames += struct.pack("<h", int(x * 32767.0))
    w.writeframes(bytes(frames)); w.close()
write("stereo_44100.wav", 44100, 2)
write("mono_48000.wav", 48000, 1)
PY
afconvert -f m4af -d aach -b 64000 stereo_44100.wav he_aac_v1_stereo_44100.m4a
afconvert -f m4af -d aach -b 32000 mono_48000.wav he_aac_v1_mono_48000.m4a
afconvert -f m4af -d aacp -b 32000 stereo_44100.wav he_aac_v2_stereo_44100.m4a
```

`afinfo` reads them as HE-AAC v1 (`aach`) 2 ch 44.1 kHz over a 22.05 kHz core,
HE-AAC v1 1 ch 48 kHz over a 24 kHz core, and HE-AAC v2 (`aacp`) 2 ch 44.1 kHz
over a 1 ch 22.05 kHz core. SHA-256:

```
c3e54048b54d0320b420b258f88da5370e665636dd04f66fab128e114d3493a9  he_aac_v1_mono_48000.m4a
173be658e701e0f653b11fb147d39bc6e085334dadeda37a68dc193da50d41bb  he_aac_v1_stereo_44100.m4a
5c3d0fb5cc1924156a9b1dcf6d6736090e5d704094c2e0ac6cacb88a497a0750  he_aac_v2_stereo_44100.m4a
```
