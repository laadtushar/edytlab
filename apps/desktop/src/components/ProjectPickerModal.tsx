/**
 * The browser's project picker (ADR 0013 §2, #1187): the person's projects
 * on the hosted server, and a field to make a new one. The desktop picks a
 * folder with the OS dialog instead (`lib/projectPicker`).
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { useDialog } from "../hooks/useDialog";
import { usePresence } from "../hooks/usePresence";
import { registerWebProjectPicker, type ProjectPickPurpose } from "../lib/projectPicker";
import { createProject, listRecentProjects, type RecentProject } from "../lib/tauri-bridge";
import { failureToShow } from "../lib/serverNotices";

const TITLES: Record<ProjectPickPurpose, string> = {
  open: "Open project",
  new: "New project",
  saveAs: "Save a copy as",
};

interface ProjectPickerModalProps {
  open: boolean;
  purpose: ProjectPickPurpose;
  /** The id `open_project` or `save_project_as` takes. */
  onPick: (id: string) => void;
  onClose: () => void;
}

export function ProjectPickerModal({ open, purpose, onPick, onClose }: ProjectPickerModalProps) {
  const { mounted, leaving, onAnimationEnd } = usePresence(open);
  const { dialogProps, headingId } = useDialog(open && mounted, onClose);
  const [projects, setProjects] = useState<RecentProject[] | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const listing = open && purpose === "open";

  useEffect(() => {
    if (!open) return;
    setName("");
    setError(null);
    setProjects(null);
    if (!listing) return;
    let live = true;
    listRecentProjects()
      .then(rows => { if (live) setProjects(rows); })
      .catch(e => { if (live) setError(failureToShow(e)); });
    return () => { live = false; };
  }, [open, listing]);

  const create = async (event: React.FormEvent) => {
    event.preventDefault();
    const trimmed = name.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setError(null);
    try {
      const made = await createProject(trimmed);
      onPick(made.path);
    } catch (e) {
      setError(failureToShow(e));
    } finally {
      setBusy(false);
    }
  };

  if (!mounted) return null;
  const inputId = `${headingId}-name`;
  return (
    <div
      className={`${leaving ? "backdrop-out" : "backdrop-in"} fixed inset-0 z-50 flex items-center justify-center bg-black/60`}
      inert={!open}
      aria-hidden={!open ? true : undefined}
      role="presentation"
      onClick={e => { if (e.target === e.currentTarget) onClose(); }}
      onAnimationEnd={onAnimationEnd}
    >
      <div
        {...dialogProps}
        className={`${leaving ? "overlay-out" : "overlay-in"} bg-[var(--surface-elev)] border border-[var(--border-strong)] rounded-xl shadow-(--shadow-dialog) w-96 p-6`}
      >
        <h2 id={headingId} className="text-sm font-semibold text-[var(--text)] tracking-wide uppercase mb-4">
          {TITLES[purpose]}
        </h2>
        {listing && (
          <div className="mb-4">
            {projects === null && !error && (
              <p className="text-xs text-[var(--text-faint)]">Loading your projects…</p>
            )}
            {projects?.length === 0 && (
              <p className="text-xs text-[var(--text-faint)]">You have no projects yet. Make one below.</p>
            )}
            {projects && projects.length > 0 && (
              <ul className="space-y-2 max-h-64 overflow-y-auto" aria-label="Your projects">
                {projects.map(p => (
                  <li key={p.path}>
                    <button
                      type="button"
                      className="ring-hover w-full text-left px-3 py-2 rounded-lg border border-[var(--border-strong)] hover:border-[var(--accent-border)] hover:bg-[var(--accent-soft)] transition"
                      onClick={() => onPick(p.path)}
                    >
                      <div className="text-sm text-[var(--text)] font-medium">{p.name}</div>
                      {p.last_opened_at && (
                        <div className="text-xs text-[var(--text-faint)]">
                          Last opened {new Date(p.last_opened_at).toLocaleString()}
                        </div>
                      )}
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}
        <form onSubmit={create} className="space-y-2">
          <label htmlFor={inputId} className="block text-xs text-[var(--text-muted)]">
            {purpose === "open" ? "Or start a new project" : "Project name"}
          </label>
          <div className="flex gap-2">
            <input
              id={inputId}
              data-dialog-initial-focus={listing ? undefined : true}
              className="flex-1 rounded-lg border border-[var(--border-strong)] bg-[var(--surface)] px-3 py-2 text-sm text-[var(--text)]"
              value={name}
              maxLength={120}
              onChange={e => setName(e.target.value)}
              placeholder="Untitled project"
            />
            <button type="submit" className="btn-primary rounded-lg px-3 py-2 text-sm" disabled={!name.trim() || busy}>
              {purpose === "saveAs" ? "Save copy" : "Create"}
            </button>
          </div>
        </form>
        {error && (
          <p role="alert" className="mt-3 text-xs text-[var(--danger)]">{error}</p>
        )}
        <button
          type="button"
          data-dialog-initial-focus={listing ? true : undefined}
          onClick={onClose}
          className="btn-secondary mt-4 w-full rounded-lg px-3 py-2 text-sm"
        >
          Cancel
        </button>
      </div>
    </div>
  );
}

/**
 * Mounted once in the browser build: answers `pickProjectDirectory` with
 * the modal. One pick at a time; a second request while one is open
 * cancels the first.
 */
export function WebProjectPicker() {
  const [purpose, setPurpose] = useState<ProjectPickPurpose | null>(null);
  const resolveRef = useRef<((id: string | null) => void) | null>(null);

  const finish = useCallback((id: string | null) => {
    resolveRef.current?.(id);
    resolveRef.current = null;
    setPurpose(null);
  }, []);

  useEffect(
    () =>
      registerWebProjectPicker(
        next =>
          new Promise<string | null>(resolve => {
            resolveRef.current?.(null);
            resolveRef.current = resolve;
            setPurpose(next);
          }),
      ),
    [],
  );

  useEffect(() => () => resolveRef.current?.(null), []);

  return (
    <ProjectPickerModal
      open={purpose !== null}
      purpose={purpose ?? "open"}
      onPick={id => finish(id)}
      onClose={() => finish(null)}
    />
  );
}
