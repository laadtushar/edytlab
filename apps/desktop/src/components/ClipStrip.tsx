/**
 * ClipStrip — the clips on a track, drawn as chips you can select,
 * move and delete (#103).
 *
 * Before this, a track split by an interior cut rendered as one
 * continuous lane. #83 gave the UI a *joined* waveform so the lane
 * wasn't blank, which was right and is also why the split became
 * invisible rather than obviously broken. The engine, tools and
 * persistence all understood clips; nothing on screen did.
 *
 * Gesture rules
 * -------------
 * The ticket's warning is that the lane surface already owns range
 * selection and loop dragging, and inferring intent from hit-testing
 * alone means a range drag can start moving audio.
 *
 * So this strip does not overlay the waveform. It is its own row above
 * it, and the waveform's pointer handlers are not touched at all — the
 * existing gestures keep working by construction rather than by
 * arbitration. That is a stronger guarantee than a modifier key, and it
 * costs a row of vertical space.
 *
 * Within the strip:
 *
 *   - pointerdown on a chip     → select it
 *   - move more than DRAG_SLOP  → begin a move; the chip follows
 *   - release                   → commit once, if it actually moved
 *   - Delete / Backspace        → remove the focused chip
 *   - arrows                    → nudge by 1% of the timeline
 *
 * A click that never exceeds DRAG_SLOP selects and writes nothing. That
 * matters because every write appends a session node, and a
 * select-by-accident that also rewrote the arrangement would be a
 * spurious undo step at best.
 */

import { useCallback, useEffect, useRef, useState } from "react";

import { isDerivedAudioPath } from "../lib/derivedAudio";
import type { ClipSummary } from "../lib/tauri-bridge";
import { pctOf, type TimeSpan } from "../lib/timelineViewport";

/** Pointer travel, in px, before a press counts as a drag. */
const DRAG_SLOP = 3;

const STRIP_HEIGHT = 22;

/**
 * Motion — see docs/motion-audit.md, which called this the biggest one
 * in the app and deferred it out of the vocabulary change.
 *
 * A cut, a split or a paste rearranges this strip. Until now every clip
 * teleported to its new place, so the only way to know what an edit did
 * was to remember where things were and compare. A chip that *travels*
 * to its new position says which clip it was and how far it moved,
 * which is the whole "explaining a change" job.
 *
 * `left`/`width` are laid out rather than composited, and normally that
 * would be the wrong pair to animate. It is fine here and worth being
 * explicit about why:
 *
 *   - The chips are `position: absolute` inside a fixed-height box, so
 *     changing one lays out nothing else on the page.
 *   - There are a handful of them, not thousands.
 *   - It runs when the clip list changes — never during playback, never
 *     during a drag, never on the render path.
 *
 * The alternative, translating on the compositor, needs pixel
 * measurement because a percentage `translateX` resolves against the
 * element's own width rather than the container's. That is real
 * machinery, and a resize observer to keep it honest, to animate two
 * properties on ten elements once per edit.
 */
const CLIP_MOTION = `left var(--dur-3) var(--ease-in-out), width var(--dur-3) var(--ease-in-out)`;

export interface ClipStripProps {
  clips: ClipSummary[];
  /** Timeline duration in seconds; 0 while audio is still loading. */
  duration: number;
  /**
   * The stretch of the session on screen, from the timeline's one axis
   * (#344). Absent or null is the whole session, which is what fit
   * shows.
   */
  view?: TimeSpan | null;
  selectedClip: number | null;
  onSelectClip: (clipIndex: number | null) => void;
  /** Commit a move. Called once per gesture, on release. */
  onMoveClip?: (clipIndex: number, startSec: number) => void;
  onRemoveClip?: (clipIndex: number) => void;
  trackName: string;
}

interface DragState {
  clipIndex: number;
  /** Pointer x where the press started. */
  originX: number;
  /** The clip's start when the press began. */
  originStart: number;
  moved: boolean;
}

/** The track a chip's clip is on, as far as its label needs it. */
export interface ClipTrack {
  name: string;
  /** How many clips the track holds. */
  clipCount: number;
}

/**
 * What a chip says.
 *
 * A clip read straight from a file the user brought is labelled with
 * that file's name, as it always has been (`ClipSummary`'s docs in
 * `commands/tracks.rs` say why the chip labels by source).
 *
 * A clip read from derived audio — the output of a destructive edit —
 * is labelled with its track's name instead, the name the lane header
 * shows (#416). Its file name is a content hash, and showing it turned
 * `music.wav` into 64 hex digits the moment it was reversed. The
 * original file's name is not something the frontend can recover from
 * that path. When the track holds several clips the chip adds its
 * position, so `Lead guitar · 1` and `Lead guitar · 2` stay distinct
 * where both halves of a cut share one derived file.
 *
 * The position is the clip's place in the track, the same number the
 * `clip N` fallback has always used, so a clip keeps its number until an
 * edit rearranges the track.
 */
export function clipLabel(
  clip: ClipSummary,
  index: number,
  track: ClipTrack,
): string {
  const position = `clip ${index + 1}`;
  if (isDerivedAudioPath(clip.source_path)) {
    const name = track.name.trim();
    if (!name) return position;
    return track.clipCount > 1 ? `${name} · ${index + 1}` : name;
  }
  const file = clip.source_path.split(/[\\/]/).pop() ?? "";
  return file || position;
}

export function ClipStrip({
  clips,
  duration,
  view,
  selectedClip,
  onSelectClip,
  onMoveClip,
  onRemoveClip,
  trackName,
}: ClipStripProps) {
  const stripRef = useRef<HTMLDivElement>(null);
  // Local starts so a drag can move a chip without a round trip per
  // frame. Replaced wholesale whenever the session says otherwise.
  const [draft, setDraft] = useState<ClipSummary[]>(clips);
  const [drag, setDrag] = useState<DragState | null>(null);

  // Whether a chip has ever been painted at a real position.
  //
  // Without this, the first paint animates every chip in from the left
  // edge — the browser transitions from the initial `left: 0` to the
  // computed one. That is a loading flourish nobody asked for, on the
  // surface that most needs to look settled, and it would fire again
  // every time the track is switched.
  const painted = useRef(false);
  useEffect(() => {
    painted.current = true;
  }, []);

  useEffect(() => {
    setDraft(clips);
  }, [clips]);

  // The chips are drawn on the lanes' axis: at fit, the whole session;
  // zoomed, only what is on screen.
  const shown: TimeSpan = view ?? { start: 0, end: duration };
  const shownSec = shown.end - shown.start;

  /** A pointer travel of `px`, in seconds on the axis shown. */
  const pxToSec = useCallback(
    (px: number): number => {
      const width = stripRef.current?.getBoundingClientRect().width ?? 0;
      if (width === 0 || shownSec <= 0) return 0;
      return (px / width) * shownSec;
    },
    [shownSec],
  );

  const xOf = (sec: number) => pctOf(sec, shown);
  const widthOf = (sec: number) => (shownSec > 0 ? (sec / shownSec) * 100 : 0);

  // Whether this render moves the view rather than the clips. A zoom or
  // a pan moves every chip, and a chip that eased there would trail the
  // waveform it labels by the length of the motion. Only an edit
  // travels; the view moves the chips the way it moves the audio, at
  // once.
  const viewKey = `${shown.start}:${shown.end}`;
  const lastViewKey = useRef(viewKey);
  const viewMoved = lastViewKey.current !== viewKey;
  useEffect(() => {
    lastViewKey.current = viewKey;
  }, [viewKey]);

  useEffect(() => {
    if (!drag) return;
    const onMove = (e: PointerEvent) => {
      const dx = e.clientX - drag.originX;
      if (!drag.moved && Math.abs(dx) < DRAG_SLOP) return;
      if (!drag.moved) setDrag({ ...drag, moved: true });
      const next = Math.max(0, drag.originStart + pxToSec(dx));
      setDraft((prev) =>
        prev.map((c, i) =>
          i === drag.clipIndex ? { ...c, start_sec: next } : c,
        ),
      );
    };
    const onUp = (e: PointerEvent) => {
      const dx = e.clientX - drag.originX;
      const moved = drag.moved || Math.abs(dx) >= DRAG_SLOP;
      setDrag(null);
      if (!moved) return; // a click, not a drag — selection only
      onMoveClip?.(drag.clipIndex, Math.max(0, drag.originStart + pxToSec(dx)));
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
  }, [drag, pxToSec, onMoveClip]);

  const onKey = useCallback(
    (e: React.KeyboardEvent, clipIndex: number) => {
      const clip = draft[clipIndex];
      if (!clip) return;
      if (e.key === "Delete" || e.key === "Backspace") {
        e.preventDefault();
        onRemoveClip?.(clipIndex);
        return;
      }
      const step = (e.shiftKey ? 0.001 : 0.01) * duration;
      let next: number | null = null;
      if (e.key === "ArrowLeft") next = Math.max(0, clip.start_sec - step);
      if (e.key === "ArrowRight") next = clip.start_sec + step;
      if (next === null) return;
      e.preventDefault();
      setDraft((prev) =>
        prev.map((c, i) => (i === clipIndex ? { ...c, start_sec: next } : c)),
      );
      onMoveClip?.(clipIndex, next);
    },
    [draft, duration, onMoveClip, onRemoveClip],
  );

  return (
    <div
      data-testid="clip-strip"
      style={{
        display: "flex",
        background: "var(--surface)",
        borderBottom: "1px solid var(--border)",
      }}
    >
      <div
        style={{
          width: 132,
          flexShrink: 0,
          background: "var(--surface-elev)",
          borderRight: "1px solid var(--border)",
          display: "flex",
          alignItems: "center",
          padding: "0 12px",
          fontFamily: "var(--font-mono)",
          fontSize: 9,
          letterSpacing: "0.05em",
          textTransform: "uppercase",
          color: "var(--text-dim)",
        }}
      >
        {draft.length === 1 ? "1 clip" : `${draft.length} clips`}
      </div>
      <div
        ref={stripRef}
        role="group"
        aria-label={`${trackName} clips`}
        // Clipped: zoomed in, a chip can run past either edge.
        style={{ flex: 1, minWidth: 0, position: "relative", height: STRIP_HEIGHT, overflow: "hidden" }}
      >
        {draft.map((clip, i) => {
          const selected = selectedClip === i;
          // The chip under the pointer must not ease. It is already
          // following the finger frame by frame, and a 320ms transition
          // on top of that turns a direct-manipulation drag into
          // something that trails behind the cursor and overshoots on
          // release — the exact feel this whole change exists to avoid.
          // Only the chips being *rearranged by an edit* travel.
          const dragging = drag?.clipIndex === i;
          const still = dragging || !painted.current || viewMoved;
          const label = clipLabel(clip, i, {
            name: trackName,
            clipCount: draft.length,
          });
          return (
            <button
              type="button"
              key={i}
              data-testid={`clip-chip-${i}`}
              className="ring-inset"
              data-selected={selected}
              aria-pressed={selected}
              aria-label={`${label}, ${clip.start_sec.toFixed(
                2,
              )} to ${(clip.start_sec + clip.length_sec).toFixed(2)} seconds`}
              onPointerDown={(e) => {
                onSelectClip(i);
                setDrag({
                  clipIndex: i,
                  originX: e.clientX,
                  originStart: clip.start_sec,
                  moved: false,
                });
              }}
              onKeyDown={(e) => onKey(e, i)}
              style={{
                position: "absolute",
                left: `${xOf(clip.start_sec)}%`,
                width: `${widthOf(clip.length_sec)}%`,
                top: 2,
                height: STRIP_HEIGHT - 4,
                // A one-sample clip must still be grabbable.
                minWidth: 8,
                background: selected
                  ? "var(--accent-soft)"
                  : "var(--surface-elev-2)",
                border: "1px solid",
                borderColor: selected
                  ? "var(--accent)"
                  : "var(--border-strong)",
                borderRadius: 3,
                color: selected ? "var(--accent-text)" : "var(--text-dim)",
                fontFamily: "var(--font-mono)",
                fontSize: 9,
                textAlign: "left",
                padding: "0 4px",
                overflow: "hidden",
                whiteSpace: "nowrap",
                textOverflow: "ellipsis",
                // The chip said `grab` and kept saying it while being
                // dragged, so the one moment the pointer was actually
                // holding something looked identical to hovering over
                // it (#211 phase 2).
                cursor: dragging ? "grabbing" : "grab",
                transition: still ? undefined : CLIP_MOTION,
              }}
              data-motion={still ? "none" : "clip-travel"}
            >
              {label}
            </button>
          );
        })}
      </div>
    </div>
  );
}
