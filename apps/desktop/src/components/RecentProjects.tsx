/**
 * RecentProjects — the list of projects this machine has opened (#156).
 *
 * Launching used to show an empty timeline: no way back to yesterday's
 * work except remembering where you put it and opening the folder
 * again. The backend has recorded recents since the project object
 * landed; this is the part that shows them.
 *
 * Deliberately not a modal or a separate screen. It sits under the
 * empty state's call to action, so "open something new" and "carry on
 * with something" are the same view — which is what they are.
 */

import type { CSSProperties } from "react";

import type { RecentProject } from "../lib/tauri-bridge";
import { transportKind } from "../lib/transport";

export interface RecentProjectsProps {
  projects: RecentProject[];
  onOpen: (path: string) => void;
  /** Drop a row without touching the project it points at. */
  onForget: (path: string) => void;
  /**
   * The list arrives with the empty state's other groups (`reveal-in`),
   * and this carries its `--i`, its place in that order.
   */
  style?: CSSProperties;
}

/**
 * "3 days ago" rather than a timestamp.
 *
 * A recents list is scanned, not read: the useful question is "is this
 * the one I had open yesterday", and an ISO string answers it slowly.
 * Anything older than a week gets the date, because "23 days ago" is
 * not a thing anyone counts.
 */
export function relativeTime(iso: string | null | undefined, now = Date.now()): string {
  if (!iso) return "";
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return "";
  const seconds = Math.max(0, Math.round((now - then) / 1000));
  if (seconds < 60) return "just now";
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} minute${minutes === 1 ? "" : "s"} ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours} hour${hours === 1 ? "" : "s"} ago`;
  const days = Math.round(hours / 24);
  if (days <= 7) return `${days} day${days === 1 ? "" : "s"} ago`;
  return new Date(then).toLocaleDateString();
}

/**
 * The folder a project lives in, shortened from the left.
 *
 * Two projects can share a name — "episode-1" under two clients — so
 * the path has to be visible. The interesting half of a long path is
 * the end, so that is the half kept.
 */
export function shortPath(path: string, max = 44): string {
  if (path.length <= max) return path;
  return `…${path.slice(-(max - 1))}`;
}

export function RecentProjects({
  projects,
  onOpen,
  onForget,
  style,
}: RecentProjectsProps) {
  if (projects.length === 0) return null;
  // In the browser a project's `path` is an opaque id (#1187): nothing to
  // show, and the row is the person's project itself, not a shortcut to
  // one, so there is no "remove from recent" either.
  const onWeb = transportKind === "http";

  return (
    <div
      data-testid="recent-projects"
      style={style}
      className="reveal-in mt-2 flex w-full max-w-lg flex-col gap-1"
    >
      <span className="px-1 pb-1 font-mono text-[10px] uppercase tracking-[0.18em] text-[var(--text-faint)]">
        Recent
      </span>
      {projects.map((p) => (
        <div
          key={p.path}
          data-testid="recent-project-row"
          data-missing={p.missing ? "true" : undefined}
          className={`
            group ring-hover flex items-center gap-3 rounded-lg
            border border-transparent px-3 py-2 text-left
            transition hover:border-[var(--accent-border)] hover:bg-[var(--surface-elev)]
          `}
        >
          {/*
            A folder that cannot be reached is not opened: opening a path
            creates a project there, which on an unplugged drive's mount
            point would make a stray empty one (#1205).
          */}
          <button
            type="button"
            data-testid={`recent-open-${p.path}`}
            onClick={() => onOpen(p.path)}
            disabled={p.missing}
            title={
              p.missing
                ? onWeb
                  ? "Folder not found"
                  : `Folder not found: ${p.path}`
                : onWeb
                  ? p.name
                  : p.path
            }
            className="flex min-w-0 flex-1 flex-col items-start text-left disabled:cursor-not-allowed"
          >
            <span
              className={
                "w-full truncate text-sm " +
                // The colour says it is gone; opacity took the row to 2.8:1.
                (p.missing ? "text-[var(--text-dim)]" : "text-[var(--text)]")
              }
            >
              {p.name}
            </span>
            {!onWeb && (
              <span className="w-full truncate font-mono text-[10px] text-[var(--text-faint)]">
                {shortPath(p.path)}
              </span>
            )}
          </button>
          <span className="shrink-0 font-mono text-[10px] text-[var(--text-faint)]">
            {p.missing ? "folder not found" : relativeTime(p.last_opened_at)}
          </span>
          {/*
            Removing a row is not removing a project, so it is quiet:
            visible on hover, and labelled for anyone who cannot hover.
          */}
          {!onWeb && <button
            type="button"
            data-testid={`recent-forget-${p.path}`}
            aria-label={`Remove ${p.name} from recent projects`}
            onClick={() => onForget(p.path)}
            className={`
              shrink-0 rounded px-1.5 py-0.5 text-[11px] leading-none
              text-[var(--text-faint)] transition
              hover:text-[var(--text-dim)] focus:opacity-100 group-hover:opacity-100
              ${p.missing ? "opacity-100" : "opacity-0"}
            `}
          >
            ✕
          </button>}
        </div>
      ))}
    </div>
  );
}
