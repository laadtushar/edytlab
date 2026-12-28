/**
 * AuditionPlayer — hear an `audition_effect` excerpt in the transcript
 * (#258).
 *
 * `audition_effect` renders the session as it *would* sound with an
 * effect added to a track's chain (or the master bus's, or a bus's: it
 * names where in `target`), and appends nothing to the store.
 * The render already worked; what was missing was any way to hear it.
 * The tool returned an absolute path, the path was printed into the
 * chat as JSON, and listening meant leaving the app and opening the
 * file in another player — so the "evaluate before you commit" workflow
 * the tool exists for was unchanged for anyone actually using the app.
 *
 * This is the player. It sits under the tool badge that produced it,
 * because an excerpt belongs to the call that rendered it rather than
 * to whatever the assistant said next.
 *
 * Two things worth knowing:
 *
 * *`transport.mediaUrl`.* The path is a real path on disk, and the webview
 * cannot open one; without a URL it fails silently, which looks exactly
 * like the bug this component fixes. The URL is the loopback media
 * server's, as the mix player's is (#1220), not the asset protocol's:
 * WebKitGTK cannot play a custom URI scheme (tauri-apps/tauri#3725), so
 * on Linux an `asset://` source ends on MEDIA_ERR_SRC_NOT_SUPPORTED
 * (#1339).
 *
 * *It is not the transport.* Playing an audition deliberately does not
 * touch the timeline playhead or the mix player. The point of an
 * audition is to compare against what you already have, and hijacking
 * the main transport to do it would lose your place.
 */

import { transport } from "../lib/transport";
import { useEffect, useState } from "react";

interface AuditionPlayerProps {
  /** Absolute path to the rendered excerpt. */
  path: string;
  /** The effect kind being auditioned, e.g. `low_pass_filter`. */
  kind: string;
  /**
   * Where it was heard, in words: "track 1", "the master bus" or
   * `bus "Drums"`. Not a track index, because only a track has one.
   */
  target: string;
  startSec: number;
  endSec: number;
  /** The tool's own summary line, shown as a caption. */
  caption?: string;
}

/** `12.5` → `12.50s`, so the two ends of a range line up. */
const secs = (n: number): string => `${n.toFixed(2)}s`;

export function AuditionPlayer({
  path,
  kind,
  target,
  startSec,
  endSec,
  caption,
}: AuditionPlayerProps) {
  // Re-derived only when the path changes: nudging a parameter renders
  // a new excerpt at a new content-addressed path, which is what makes
  // the element reload rather than replay the previous audio. Until the
  // URL is known the element has no source, rather than the last one.
  const [src, setSrc] = useState<{ path: string; url: string } | null>(null);
  useEffect(() => {
    let current = true;
    void transport.mediaUrl(path).then((url) => {
      if (current) setSrc({ path, url });
    });
    return () => {
      current = false;
    };
  }, [path]);

  const label = `Audition of ${kind} on ${target}, ${secs(startSec)} to ${secs(endSec)}`;

  return (
    <figure
      data-testid="audition-player"
      className="m-0 flex w-full max-w-sm flex-col gap-1 rounded-md border border-[var(--border)] p-2"
    >
      <figcaption className="flex items-baseline justify-between gap-2 text-[10px] text-[var(--text-faint)]">
        <span className="font-mono uppercase tracking-[0.14em]">{kind}</span>
        <span>
          {target} · {secs(startSec)}–{secs(endSec)}
        </span>
      </figcaption>
      {/* eslint-disable-next-line jsx-a11y/media-has-caption --
          a rendered audio excerpt has no captions to offer; the
          aria-label carries what a caption would say. */}
      <audio
        data-testid="audition-audio"
        controls
        preload="metadata"
        src={src?.path === path ? src.url : undefined}
        aria-label={label}
        className="w-full"
      />
      {caption ? (
        <span
          data-testid="audition-caption"
          className="text-[10px] text-[var(--text-faint)]"
        >
          {caption}
        </span>
      ) : null}
    </figure>
  );
}
