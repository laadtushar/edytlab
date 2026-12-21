#!/usr/bin/env bash
# Take the app frames for the social images from the site's own videos, and for
# theme 5 from footage/history-graph.mp4, a short take of the History graph kept
# here (the site's videos never open the Graph tab).
#
#   bash marketing/social-kit/images/extract-frames.sh
#
# One frame of one video at a named second, cropped to part of the app. Nothing
# is drawn on, resized or recoloured. Needs ffmpeg. The frames it writes are
# committed in frames/, so a render does not need it.
#
# Two crops of each frame:
#   tN-chat.png  the chat with the lane beside it, about 1.5 to 1.8 wide for each tall
#                (every canvas but Pinterest)
#   tN-pin.png   a narrower crop of the same frame, about 1.0 to 1.3 (Pinterest)
#
# Each crop's top edge falls in the clear gap above a line of the chat (found by
# scanning the pixels for an empty row, not by eye), so no line is sliced; no
# crop includes the mouse pointer, the video's own speed badge, its title or
# caption, or the status bar with the app's version.
set -euo pipefail
cd "$(dirname "$0")/../../.."
OUT=marketing/social-kit/images/frames
D=website/public/demos
F=marketing/social-kit/images/footage

# Every frame, as grab <name> <video> <seconds> <x> <y> <w> <h>.
frames() {

# 1 Describe the edit: dj-one-prompt-transition at 36 s (1280x776 recording).
# The typed request and the five edits it became (Time stretch, Fade, Shift in time, Fade, Low-pass filter),
# with the lanes beside it. The crops stop at y 496, above the pointer, which rests at x 1136 y 513.
grab t1-chat $D/dj-one-prompt-transition.mp4 36 575 91 705 406
grab t1-pin  $D/dj-one-prompt-transition.mp4 36 800 91 480 406

# 2 A DJ transition in one sentence: dj-beatmatched-transition at 106 s (1280x776 recording).
# After the blend: Claude's reply on the fades and the filter that cuts in at once. The crops stop at y 493,
# above the pointer (a text cursor at x 1136 from y 496).
grab t2-chat $D/dj-beatmatched-transition.mp4 106 575 80 705 414
grab t2-pin  $D/dj-beatmatched-transition.mp4 106 800 80 480 414

# 3 Extend a club intro: dj-extended-club-intro at 72 s.
# After the turn: Claude's summary of the 16-bar intro (the copy, the high-pass until 30.97 s) and the first
# thing to check by ear. The crops stop at y 479, above the pointer at y 513.
grab t3-chat $D/dj-extended-club-intro.mp4 72 575 80 705 400
grab t3-pin  $D/dj-extended-club-intro.mp4 72 800 80 480 400

# 4 Your audio stays on your computer: dj-mini-mix at 110 s, while the mix plays.
# Claude's reply on the limiter and the final loudness, with the three lanes beside it (the pointer is on
# the Play button, above the crops).
grab t4-chat $D/dj-mini-mix.mp4 110 575 188 705 412
grab t4-pin  $D/dj-mini-mix.mp4 110 800 188 480 412

# 5 Every edit is a version: footage/history-graph.mp4 at 6 s (1600x970; filmed 2026-12-21 from a main build
# by the 9-promo-s8b-broll-graph story, no model involved). The History graph zoomed in: two abandoned
# branches and the line that stays, fanning out from the load node. The zoom has settled (5.53 s to 6.67 s).
# The crops start at y 100, below the load node (its label is the harness's temporary folder), and stop at
# y 495, above the hand pointer.
grab t5-chat $F/history-graph.mp4 6 290 100 680 395
grab t5-pin  $F/history-graph.mp4 6 370 100 500 395

# 6 Free and open source: dj-mini-mix at 78 s. The chat's run of tool calls (Track volume, Measure,
# Effect settings, three Gain) beside the three lanes. The crops stop at y 511, above the pointer at y 513.
grab t6-chat $D/dj-mini-mix.mp4 78 575 91 705 421
grab t6-pin  $D/dj-mini-mix.mp4 78 800 91 480 421
}

# Check every recording and frame before writing any: the recordings must be the
# fixed read-only shared sources in ../artifact/paths.mjs or inside this project, the frames stay here.
INPUTS=()
OUTPUTS=("$OUT")
grab() { INPUTS+=("$2"); OUTPUTS+=("$OUT/$1.png"); }
frames
node --input-type=module -e '
import { pathToFileURL } from "node:url";
const [count, ...paths] = process.argv.slice(1);
const { checkInputPath, checkOutputPath } = await import(pathToFileURL("marketing/social-kit/artifact/paths.mjs"));
try {
  paths.slice(0, +count).forEach(checkInputPath);
  paths.slice(+count).forEach(checkOutputPath);
} catch (error) {
  console.error(error.message);
  process.exit(1);
}' "${#INPUTS[@]}" "${INPUTS[@]}" "${OUTPUTS[@]}"

mkdir -p "$OUT"
grab() {
  ffmpeg -v error -y -ss "$3" -i "$2" -frames:v 1 -vf "crop=$6:$7:$4:$5" "$OUT/$1.png"
}
frames
