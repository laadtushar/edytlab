"""Checks a take filmed by run-take.sh before it is cut.

    python3 verify-take.py <run folder> <story-id>

Prints the story's status, the video's streams and frame rate, frames the recorder dropped or
duplicated (from the packet times and from ffmpeg's own log), decode errors, and the proxy's spend.
For each "Listen" / "Before" / "The mastered" caption of a DJ demo it also measures the loudness and
the tempo (an onset autocorrelation at 120, 124 and 128 BPM, and the peak over 100-140 BPM) of the
window played at normal speed, so a silent or off-tempo mix shows before the cut. Needs numpy, ffmpeg.
"""
import json
import os
import re
import subprocess
import sys

import numpy as np

run, sid = os.path.realpath(sys.argv[1]), sys.argv[2]
found = [x for x in json.load(open(f"{run}/results.json")) if x["id"] == sid]
if not found: sys.exit(f"no result for {sid} in {run}/results.json")
r = found[0]
print("status", r["status"], r.get("error", "")[:200])
if "video" not in r: sys.exit("no video: the story recorded nothing (see the status above and suite.log)")
# An absolute path inside the run folder: ffmpeg never reads it as an option, and results.json cannot point elsewhere.
mkv = os.path.realpath(os.path.join(run, r["video"]))
if not mkv.startswith(run + os.sep): sys.exit(f"video path leaves the run folder: {r['video']}")
for s in r["steps"]:
    if "mix player" in s["caption"] or "correction" in s["caption"]: print("  note:", s["caption"][:160])
def probe(*a): return subprocess.run(["ffprobe", "-v", "error", *a, "-of", "json", mkv], capture_output=True, text=True).stdout
info = json.loads(probe("-show_entries", "format=duration:stream=index,codec_type,start_time,avg_frame_rate,width,height"))
print("format dur", info["format"]["duration"], [(s["codec_type"], s.get("width"), s.get("height"), s["start_time"], s["avg_frame_rate"]) for s in info["streams"]])
astart = float([s for s in info["streams"] if s["codec_type"] == "audio"][0]["start_time"])
pk = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time", "-of", "csv=p=0", mkv], capture_output=True, text=True).stdout.split()
t = np.array(sorted(float(x) for x in pk if x)); d = np.diff(t); n = len(t); span = t[-1] - t[0]
gaps = d[d > 1.5 / 30]; miss = int(np.sum(np.round(gaps * 30) - 1))
print(f"frames {n} over {span:.1f}s = {n/span:.3f} fps; gaps>1.5 frame: {len(gaps)}, missing ~{miss} ({100*miss/(span*30):.2f}%), max gap {d.max():.3f}s, near-dup(<0.5 frame) {int(np.sum(d < 0.5/30))}")
log = open(mkv + ".log", errors="ignore").read().replace("\r", "\n")
last = [l for l in log.split("\n") if l.startswith("frame=")][-1]
f_ = int(re.search(r"frame=\s*(\d+)", last).group(1))
def count(key):
    m = re.search(key + r"=\s*(\d+)", last)
    return int(m.group(1)) if m else 0
du, dr = count("dup"), count("drop")
print(f"ffmpeg log: frame={f_} dup={du} drop={dr} -> {(du+dr)*100/max(1,f_):.2f}%")
dec = subprocess.run(["ffmpeg", "-v", "error", "-i", mkv, "-f", "null", "-"], capture_output=True, text=True).stderr
print("decode errors:", len(dec.strip().splitlines()), dec.strip().splitlines()[:3])
def load(a, b):
    p = subprocess.run(["ffmpeg", "-v", "error", "-ss", str(a), "-t", str(b - a), "-i", mkv, "-map", "0:a", "-ac", "1", "-ar", "22050", "-f", "s16le", "-"], capture_output=True).stdout
    return np.frombuffer(p, np.int16).astype(float) / 32768
def tempo(x, sr=22050):
    # low band (~20-250 Hz) spectral-flux onset envelope, autocorrelation at each tempo's lag
    n = 2048; h = 64; w = np.hanning(n); fr = []
    for i in range(0, len(x) - n, h): fr.append(np.abs(np.fft.rfft(x[i:i + n] * w))[2:24])
    S = np.log1p(np.array(fr) * 100); fl = np.maximum(0, np.diff(S, axis=0)).sum(1); fl -= fl.mean()
    ac = np.correlate(fl, fl, "full")[len(fl) - 1:]; ac /= ac[0]; fps = sr / h
    at = lambda bpm: float(np.interp(60 / bpm * fps, np.arange(len(ac)), ac))
    scan = np.arange(100, 140.01, 0.25); vals = [at(b) for b in scan]
    return {"120": round(at(120), 3), "124": round(at(124), 3), "128": round(at(128), 3), "peak": float(scan[int(np.argmax(vals))])}
for c in r["captions"]:
    if not re.match(r"(Listen|Before|The mastered)", c["text"]): continue
    p1 = next((p for p in r["paces"] if p["at"] >= c["at"] and p["speed"] == 1), None)
    p2 = next((p for p in r["paces"] if p1 and p["at"] > p1["at"] and p["speed"] != 1), None)
    if not p1: print("no listen pace for", c["text"]); continue
    a = p1["at"] / 1000 - astart + 1.0; b = (p2["at"] / 1000 - astart if p2 else a + 9) - 1.0
    x = load(a, b); rms = 20 * np.log10(np.sqrt(np.mean(x ** 2)) + 1e-12)
    print(f"LISTEN '{c['text']}' audio {a:.1f}-{b:.1f}s rms {rms:.1f} dBFS ac {tempo(x)}")
try:
    print("usage", open(f"{run}/usage-{sid}.json").read())
except FileNotFoundError:
    print("usage: no usage file (was the take filmed by run-take.sh?)")
