#!/usr/bin/env bash
# Take the app frames for the social images from the site's own videos.
#
# Refuses today (#1129): themes 1, 5 and 6 were cut from the v0.7.0 promo video,
# which was retired from the tree on 2026-12-20, and no current recording holds
# those moments yet. Their committed frames in frames/ stay valid. The script
# still checks every path below before it refuses, and it writes nothing.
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
# Themes with no recording until #1129 brings new footage; empty once it does.
MISSING="1 5 6"

# Every frame, as grab <name> <video> <seconds> <x> <y> <w> <h>.
frames() {

# 1 Describe the edit: no current recording (#1129); frames/t1-*.png came from the retired v0.7.0 video at 11 s.

# 2 A DJ transition in one sentence: dj-beatmatched-transition at 84 s (1280x776 recording).
# After the turn has ended (the pointer has left the chat): Claude's reply on the filter and the bars.
grab t2-chat $D/dj-beatmatched-transition.mp4 84 575 94 705 467
grab t2-pin  $D/dj-beatmatched-transition.mp4 84 800 94 480 467

# 3 Extend a club intro: dj-extended-club-intro at 50.5 s. The crop stops at y 398 so the mouse pointer, which rests over the reply below that, is not in it.
# After the turn: Claude's summary of the 16-bar intro (new length, where the music comes in).
grab t3-chat $D/dj-extended-club-intro.mp4 50.5 575 100 705 298
grab t3-pin  $D/dj-extended-club-intro.mp4 52 800 112 480 449

# 4 Your audio stays on your computer: dj-mini-mix at 72 s.
# After the turn: Claude's reply on loudness and the limiter, with the third lane beside it.
grab t4-chat $D/dj-mini-mix.mp4 72 575 176 705 406
grab t4-pin  $D/dj-mini-mix.mp4 72 800 176 480 406

# 5 Every edit is a version, 6 Free and open source: no current recording (#1129); frames/t5-*.png and
# t6-*.png came from the retired v0.7.0 video at 28.5 s and 44 s.
}

# Check every recording and frame before writing any: the recordings must be the
# fixed read-only shared sources in ../artifact/paths.mjs, the frames stay here.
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

if [ -n "$MISSING" ]; then
  echo "Refused: themes $MISSING have no recording to cut frames from since the v0.7.0 promo was retired." >&2
  echo "Their committed frames in $OUT stay as they are. New footage is tracked in" >&2
  echo "https://github.com/laadtushar/edytlab/issues/1129; nothing was written." >&2
  exit 1
fi

mkdir -p "$OUT"
grab() {
  ffmpeg -v error -y -ss "$3" -i "$2" -frames:v 1 -vf "crop=$6:$7:$4:$5" "$OUT/$1.png"
}
frames
