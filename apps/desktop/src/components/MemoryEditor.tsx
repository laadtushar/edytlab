/**
 * MemoryEditor — two-textarea pane for the global + project memory
 * files. Powers the `Memory` tab of the Settings panel.
 *
 * Behaviour notes:
 *  - On mount we read both scopes from the backend. A scope that fails
 *    to read (no project open, or a file that is not UTF-8) has a
 *    disabled textarea with an inline note, so it cannot be saved over.
 *  - Each scope has its own save button. Saves are explicit (no
 *    auto-save) because memory edits are deliberate — same model the
 *    user has for `~/.claude/CLAUDE.md`.
 *  - "Save" disables until the value differs from the last persisted
 *    snapshot, so a no-op click is impossible.
 */

import {
  useEffect,
  useState,
  type Dispatch,
  type SetStateAction,
} from "react";

import { readMemory, writeMemory, type MemoryScope } from "../lib/tauri-bridge";

interface PaneState {
  /** Last value loaded from / saved to disk. The save button uses
   *  this as the dirty-state baseline. */
  saved: string;
  /** The textarea's current value. */
  draft: string;
  /** Set when the read failed. `"no-project"` is the expected case
   *  for the project pane when no project is open. */
  error: string | null;
  /** True while a save round-trip is in flight. */
  saving: boolean;
  /** Last save outcome — drives the inline status line. */
  status: "idle" | "saved" | "error";
  statusMessage: string;
}

const EMPTY: PaneState = {
  saved: "",
  draft: "",
  error: null,
  saving: false,
  status: "idle",
  statusMessage: "",
};

export function MemoryEditor() {
  const [global, setGlobal] = useState<PaneState>(EMPTY);
  const [project, setProject] = useState<PaneState>(EMPTY);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const g = await readMemory("global");
        if (!cancelled)
          setGlobal({ ...EMPTY, saved: g, draft: g });
      } catch (err) {
        if (!cancelled)
          setGlobal({ ...EMPTY, error: String(err) });
      }
      try {
        const p = await readMemory("project");
        if (!cancelled)
          setProject({ ...EMPTY, saved: p, draft: p });
      } catch (err) {
        if (!cancelled)
          setProject({ ...EMPTY, error: String(err) });
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const handleSave = async (
    scope: MemoryScope,
    pane: PaneState,
    setPane: Dispatch<SetStateAction<PaneState>>,
  ) => {
    const sent = pane.draft;
    setPane({ ...pane, saving: true, status: "idle", statusMessage: "" });
    // Onto the pane as it is when the write answers: the person may have
    // typed on while it was in flight.
    try {
      await writeMemory(scope, sent);
      setPane((now) => ({
        ...now,
        saving: false,
        saved: sent,
        status: "saved",
        statusMessage: "Saved.",
      }));
    } catch (err) {
      setPane((now) => ({
        ...now,
        saving: false,
        status: "error",
        statusMessage: String(err),
      }));
    }
  };

  return (
    <div data-testid="memory-editor" className="space-y-5">
      <Pane
        scope="global"
        label="Global memory"
        helper="Applies to every project. Stored at ~/.edytlab/memory.md."
        pane={global}
        setPane={setGlobal}
        onSave={handleSave}
      />
      <Pane
        scope="project"
        label="Project memory"
        helper="Applies only to the currently open project. Stored at <project>/.edytlab/EDYTLAB.md."
        pane={project}
        setPane={setProject}
        onSave={handleSave}
      />
    </div>
  );
}

interface PaneProps {
  scope: MemoryScope;
  label: string;
  helper: string;
  pane: PaneState;
  setPane: Dispatch<SetStateAction<PaneState>>;
  onSave: (
    scope: MemoryScope,
    pane: PaneState,
    setPane: Dispatch<SetStateAction<PaneState>>,
  ) => Promise<void>;
}

function Pane({ scope, label, helper, pane, setPane, onSave }: PaneProps) {
  // Project-scope read fails with "no project open" when there isn't
  // one; we render the textarea as read-only with an inline hint.
  const projectMissing =
    scope === "project" &&
    pane.error !== null &&
    pane.error.toLowerCase().includes("no project");

  // A file that did not read (not UTF-8, say) shows as an empty box, and
  // saving that box would replace the file.
  const disabled = pane.error !== null;
  const dirty = !disabled && pane.draft !== pane.saved;

  return (
    <section data-testid={`memory-pane-${scope}`} className="space-y-1.5">
      <div className="flex items-baseline justify-between">
        <label
          htmlFor={`memory-textarea-${scope}`}
          className="font-mono text-[10px] uppercase tracking-[0.18em] text-[var(--text-faint)]"
        >
          {label}
        </label>
        <span className="text-[10px] text-[var(--text-faint)]">{helper}</span>
      </div>
      <textarea
        id={`memory-textarea-${scope}`}
        data-testid={`memory-textarea-${scope}`}
        value={pane.draft}
        disabled={disabled}
        onChange={(e) =>
          setPane({
            ...pane,
            draft: e.target.value,
            status: "idle",
            statusMessage: "",
          })
        }
        rows={6}
        placeholder={
          projectMissing
            ? "Open a project to edit project memory."
            : scope === "global"
            ? "Notes the assistant should remember across every project…"
            : "Notes specific to this project…"
        }
        className="
          field
          w-full resize-y
          px-3 py-2 font-mono text-xs
          outline-none
          transition
          placeholder:font-sans
          disabled:cursor-not-allowed disabled:opacity-50
        "
      />
      <div className="flex items-center justify-between gap-2">
        <span
          data-testid={`memory-status-${scope}`}
          className={
            "text-xs " +
            (pane.status === "error"
              ? "text-[var(--danger)]"
              : pane.status === "saved"
              ? "text-[var(--success)]"
              : "text-[var(--text-faint)]")
          }
        >
          {pane.statusMessage ||
            (pane.error && !projectMissing
              ? `Could not read this file, so editing it here is turned off to keep it as it is. ${pane.error}`
              : "")}
        </span>
        <button
          type="button"
          data-testid={`memory-save-${scope}`}
          disabled={!dirty || pane.saving}
          onClick={() => void onSave(scope, pane, setPane)}
          className="btn-primary px-3 py-1 text-xs transition"
        >
          {pane.saving ? "Saving…" : "Save"}
        </button>
      </div>
    </section>
  );
}
