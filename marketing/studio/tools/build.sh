#!/usr/bin/env bash
# The silent render of the given compositions (marketing/video-sop.md stage 4), into work/:
#   <Comp>.silent.mp4   the picture only, near-lossless H.264 (stage 6 adds the sound with launch-video/tools/audio.py)
#   cues/<Comp>.json    the sound cues, and <Comp>.srt the on-screen words (cuts only; a title card has neither)
# The colours are checked against the site first (scripts/tokens.ts --check: also every text colour >= 4.5:1, Q5), and
# every word is measured against the layout's safe area while each frame is drawn (SafeCheck.tsx, Q4): a violation stops the render.
# Needs: pnpm install --ignore-workspace, node 22, ffmpeg, and network for Remotion's headless shell on first use (or REMOTION_BROWSER_EXECUTABLE; see remotion.config.ts).
set -euo pipefail
if [[ "${1:-}" = "--help" || "${1:-}" = "-h" || $# -eq 0 ]]; then
  sed -n '2,7s/^# //p' "$0"
  echo "usage: tools/build.sh <Comp...>"
  exit 0
fi
cd "$(dirname "$0")/.."
mkdir -p work
node scripts/tokens.ts --check >/dev/null
node scripts/cues.ts "$@"
node scripts/render.ts "$@" ${NO_BUNDLE:+--no-bundle}
for id in "$@"; do
  ffprobe -v error -show_entries stream=codec_name,profile,pix_fmt,width,height,r_frame_rate -show_entries format=duration -of compact "work/$id.silent.mp4"
done
