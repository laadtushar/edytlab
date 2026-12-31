"""Audio checks for the #866 simulated-microphone run. Prints one JSON object.

  analyze.py take <wav>            length, where the 997 Hz tone starts, gaps in it
  analyze.py align <beat> <take>   lag between the punched take and the beat it was recorded against
  analyze.py fixtures <dir>        write beat.wav, silence.wav, sine40.wav, sine190.wav (48 kHz stereo 16-bit)
Same maths as the Linux run of dev.951 (align.py, take.py).
"""
import json, sys, wave  # wave: write() only
import numpy as np


def rd(f):
    """Mono mix and rate of a WAV: 16/24/32-bit integer PCM or 32-bit float,
    plain or WAVE_FORMAT_EXTENSIBLE. Reads the chunks itself: the `wave`
    module refuses float files, and a 32-bit file's format tag, not its
    values, says whether it is integer (sox writes int32) or float (the
    app writes f32). Guessing from the values read sox's int32 references
    as float, which gave NaN ("reference unreadable", #1422)."""
    import struct
    b = open(f, "rb").read()
    if b[:4] != b"RIFF" or b[8:12] != b"WAVE":
        raise SystemExit(f"not a WAV: {f}")
    i, fmt = 12, None
    while i + 8 <= len(b):
        cid, size = b[i:i + 4], struct.unpack("<I", b[i + 4:i + 8])[0]
        body = b[i + 8:i + 8 + size]
        if cid == b"fmt ":
            tag, ch, sr, _, _, bits = struct.unpack("<HHIIHH", body[:16])
            if tag == 0xFFFE:
                tag = struct.unpack("<H", body[24:26])[0]
            fmt = (tag, ch, sr, bits)
        elif cid == b"data" and fmt:
            tag, ch, sr, bits = fmt
            if tag == 3 and bits == 32:
                d = np.frombuffer(body[:len(body) // 4 * 4], "<f4").astype(float)
            elif tag == 1 and bits == 32:
                d = np.frombuffer(body[:len(body) // 4 * 4], "<i4").astype(float) / 2**31
            elif tag == 1 and bits == 16:
                d = np.frombuffer(body[:len(body) // 2 * 2], "<i2").astype(float) / 32768
            elif tag == 1 and bits == 24:
                u = np.frombuffer(body[:len(body) // 3 * 3], np.uint8).reshape(-1, 3)
                d = (u[:, 0].astype(np.int32) | (u[:, 1].astype(np.int32) << 8) | (u[:, 2].astype(np.int8).astype(np.int32) << 16)).astype(float) / 2**23
            else:
                raise SystemExit(f"unsupported WAV format tag {tag}, {bits} bits: {f}")
            d = d[:len(d) // ch * ch]
            return d.reshape(-1, ch).mean(1), sr
        i += 8 + size + (size & 1)
    raise SystemExit(f"no data chunk: {f}")


def rd_any(f):
    return rd(f)


def take(f):
    m, sr = rd_any(f)
    out = {"seconds": len(m) / sr, "rate": sr, "peak": float(np.abs(m).max())}
    env = np.convolve(np.abs(m), np.ones(480) / 480, "same")
    act = np.where(env > 0.05)[0]
    if len(act) == 0:
        out.update(onset=None, tone_seconds=0.0, glitches=-1)
        return out
    out["onset"] = round(act[0] / sr, 3)
    a, b = act[0] + 4800, act[-1] - 4800
    s = m[a:b]
    out["tone_seconds"] = (act[-1] - act[0]) / sr
    if len(s) < 3:
        out["glitches"] = -1
        return out
    w = 2 * np.pi * 997 / sr
    r = s[2:] - 2 * np.cos(w) * s[1:-1] + s[:-2]
    amp = np.sqrt(2) * np.sqrt((s**2).mean())
    bad = np.where(np.abs(r) > 0.02 * amp)[0]
    out["glitches"] = int(len(bad))
    out["first_glitches"] = [round((a + i) / sr, 3) for i in bad[:8]]
    # Group flagged samples into events (a single click flags a few neighbouring samples).
    ev = [] if len(bad) == 0 else [bad[0]] + [bad[k] for k in range(1, len(bad)) if bad[k] - bad[k - 1] > 48]
    out["glitch_events"] = [round((a + i) / sr, 3) for i in ev[:20]]
    if ev:
        i = int(ev[0])
        out["worst_residual"] = round(float(np.abs(r[max(0, i - 48):i + 48]).max() / amp), 4)
    return out


def align(fa, fb):
    a, sr = rd_any(fa)
    b, _ = rd_any(fb)
    nz = np.where(np.abs(b) > 1e-3)[0]
    s0, e0 = nz[0] / sr, nz[-1] / sr
    s, e = int((s0 + 0.1) * sr), int((e0 - 0.1) * sr)
    A, B = a[s:e], b[s:e]
    c = np.fft.irfft(np.fft.rfft(B, 2 * len(B)) * np.conj(np.fft.rfft(A, 2 * len(A))))
    lag = int(np.argmax(c))
    lag = lag if lag < len(B) else lag - 2 * len(B)
    y0, y1, y2 = c[lag - 1], c[lag], c[(lag + 1) % len(c)]
    frac = 0.5 * (y0 - y2) / (y0 - 2 * y1 + y2)
    return {"span": "%.3f-%.3f s" % (s0, e0), "lag_ms": float((lag + frac) / sr * 1000),
            "corr": float(np.corrcoef(A, np.roll(B, -lag))[0, 1]),
            "level_ratio": float(np.sqrt((B**2).mean() / (A**2).mean()))}


def write(path, x, sr=48000):
    y = (np.clip(x, -1, 1) * 32767).astype("<i2")
    y = np.stack([y, y], 1)
    w = wave.open(path, "wb")
    w.setnchannels(2); w.setsampwidth(2); w.setframerate(sr)
    w.writeframes(y.tobytes())
    w.close()


def fixtures(d):
    sr = 48000
    rng = np.random.default_rng(866)
    n = 20 * sr
    beat = np.zeros(n)
    t = np.arange(int(0.12 * sr)) / sr
    kick = np.sin(2 * np.pi * (50 + 120 * np.exp(-t * 30)) * t) * np.exp(-t * 18)
    hat = rng.standard_normal(int(0.03 * sr)) * np.exp(-np.arange(int(0.03 * sr)) / sr * 120) * 0.3
    for i in range(0, n - len(kick), sr // 2):           # 120 bpm kick
        beat[i:i + len(kick)] += kick * 0.6
    for i in range(sr // 4, n - len(hat), sr // 2):       # off-beat hats
        beat[i:i + len(hat)] += hat
    beat += rng.standard_normal(n) * 0.02                  # broadband bed, for correlation
    write(f"{d}/beat.wav", beat * 0.7)
    write(f"{d}/silence.wav", np.zeros(n))
    for secs in (40, 190):
        write(f"{d}/sine{secs}.wav", 0.4 * np.sin(2 * np.pi * 997 * np.arange(secs * sr) / sr))
    return {"written": d}


def punchcheck(project, beat_path, take_name):
    """Where the session put a punched take, and how well it lines up with the beat under it.
    Reads the clip's placement from the project's node files (start_in_track, in source frames),
    so no rendering is needed: used on the Mac, where the app has no WebDriver to ask."""
    import glob, os
    clips = []
    def walk(o):
        if isinstance(o, dict):
            if "start_in_track" in o and "source_path" in o:
                clips.append(o)
            for v in o.values():
                walk(v)
        elif isinstance(o, list):
            for v in o:
                walk(v)
    # The head node is the session as it stands after the punch.
    store = os.path.join(project, ".audiograph")
    head = open(os.path.join(store, "head")).read().strip()
    walk(json.load(open(os.path.join(store, "nodes", head[:2], head + ".json"))))
    named = [c for c in clips if take_name in str(c["source_path"])]
    # A punch may place a file cut from the take rather than the take itself: then it is the one
    # clip whose source is neither fixture.
    # Both fixtures sit at the start of their lanes (the app may rename their copies, run 13), so
    # the punched clip is the one placed later in a lane.
    other = [c for c in clips if int(c["start_in_track"]) > 0]
    pick = named or other
    if not pick:
        # dev.951 writes the punched lane as one new file under derived/ (run 15): read the punch
        # from that file at track time, against the beat at the same track time.
        d = [c for c in clips if "/derived/" in str(c["source_path"]).replace("\\", "/")]
        if d:
            c = d[-1]
            t, sr = rd_any(str(c["source_path"]))
            b, sr2 = rd_any(beat_path)
            assert sr == sr2, (sr, sr2)
            off, st = int(c["source_offset"]), int(c["start_in_track"])
            env = np.convolve(np.abs(t), np.ones(480) / 480, "same")
            act = np.where(env > 0.02)[0]
            if len(act) == 0:
                return {"error": "punched lane file is silent: " + str(c["source_path"])}
            a0, a1 = int(act[0]), int(act[-1])
            tr0 = a0 - off + st  # track frame of the first sound
            B = t[a0:a1]
            A = b[tr0:tr0 + len(B)]
            B = B[:len(A)]
            s0, e0 = int(0.1 * sr), len(B) - int(0.1 * sr)
            A, B = A[s0:e0], B[s0:e0]
            cc = np.fft.irfft(np.fft.rfft(B, 2 * len(B)) * np.conj(np.fft.rfft(A, 2 * len(A))))
            lag = int(np.argmax(cc)); lag = lag if lag < len(B) else lag - 2 * len(B)
            y0, y1, y2 = cc[lag - 1], cc[lag], cc[(lag + 1) % len(cc)]
            frac = 0.5 * (y0 - y2) / (y0 - 2 * y1 + y2)
            return {"span": "%.3f-%.3f s (lane file)" % (tr0 / sr, (tr0 + a1 - a0) / sr), "lag_ms": float((lag + frac) / sr * 1000),
                    "corr": float(np.corrcoef(A, np.roll(B, -lag))[0, 1])}
        return {"error": "no punched clip in head %s: %s" % (head[:8], [(str(c["source_path"]), c["start_in_track"]) for c in clips])}
    c = pick[-1]
    src = str(c["source_path"])
    take_path = src if os.path.isabs(src) else os.path.join(project, src)
    if not os.path.exists(take_path):
        take_path = os.path.join(store, "clipboard", os.path.basename(src))
    t, sr = rd_any(take_path)
    b, sr2 = rd_any(beat_path)
    assert sr == sr2, (sr, sr2)
    off, n, start = int(c["source_offset"]), int(c["length"]), int(c["start_in_track"])
    B = t[off:off + n]
    A = b[start:start + len(B)]
    B = B[:len(A)]
    s0, e0 = int(0.1 * sr), len(B) - int(0.1 * sr)
    A, B = A[s0:e0], B[s0:e0]
    cc = np.fft.irfft(np.fft.rfft(B, 2 * len(B)) * np.conj(np.fft.rfft(A, 2 * len(A))))
    lag = int(np.argmax(cc))
    lag = lag if lag < len(B) else lag - 2 * len(B)
    y0, y1, y2 = cc[lag - 1], cc[lag], cc[(lag + 1) % len(cc)]
    frac = 0.5 * (y0 - y2) / (y0 - 2 * y1 + y2)
    return {"span": "%.3f-%.3f s" % (start / sr, (start + n) / sr), "lag_ms": float((lag + frac) / sr * 1000),
            "corr": float(np.corrcoef(A, np.roll(B, -lag))[0, 1])}


if __name__ == "__main__":
    cmd = sys.argv[1]
    res = (take(sys.argv[2]) if cmd == "take" else align(sys.argv[2], sys.argv[3]) if cmd == "align"
           else punchcheck(sys.argv[2], sys.argv[3], sys.argv[4]) if cmd == "punchcheck" else fixtures(sys.argv[2]))
    print(json.dumps(res))
