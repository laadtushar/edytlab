/**
 * SkillsEditor — CRUD UI for `~/.edytlab/skills/*.md`.
 *
 * Layout: list on the left, editor on the right. The list calls
 * `listSkills`; selecting a row populates the editor via
 * `readSkill`. The editor has a frontmatter form (name, description,
 * trigger, keywords / pattern, enabled) plus a body textarea. Save
 * goes through `upsertSkill`; Delete confirms then `deleteSkill`s.
 * "New" creates a stub draft that becomes a real skill on first Save.
 * The list / save / delete state lives in `useRecordEditor`. A file the
 * library could not read (edited by hand outside the app) is listed
 * under the skills with the reason, so the user can find and fix it, or
 * delete it here (#1368); it cannot be opened here.
 */

import { useState } from "react";

import {
  deleteSkill,
  listSkills,
  readSkill,
  upsertSkill,
  type SkillContent,
  type SkillSummary,
} from "../lib/tauri-bridge";
import { IDENTIFIER_INPUT } from "../lib/identifierInput";
import { transportKind } from "../lib/transport";
import { useRecordEditor } from "../lib/useRecordEditor";
import {
  EditorBody,
  EditorFooter,
  BodyRow,
  DescriptionRow,
  EditorLayout,
  NameRow,
  Row,
} from "./RecordEditorParts";

/** On the web the skills folder is on the server, out of the person's reach. */
const onWeb = transportKind === "http";

/**
 * A name `delete_skill` takes: `validate_skill_name` in
 * `crates/app-core/src/commands/skill_library.rs`. A hand-made file whose
 * stem is outside it (a space, say) is listed, but only the folder can
 * remove it.
 */
const DELETABLE_NAME = /^[A-Za-z0-9_-]{1,64}$/;

const DRAFT_DEFAULT: SkillContent = {
  name: "",
  description: "",
  trigger: "always",
  keywords: [],
  pattern: "",
  enabled: true,
  body: "",
};

export function SkillsEditor() {
  const ed = useRecordEditor<SkillContent, SkillSummary>({
    fetchList: listSkills,
    read: readSkill,
    upsert: upsertSkill,
    remove: deleteSkill,
    newDraft: () => ({ ...DRAFT_DEFAULT }),
    nameOf: (c) => c.name,
    noun: "skill",
    // The backend upsert is unconditional, as for profiles: a new skill
    // under a taken name replaced the old one and said "Saved." A skill is
    // a file named for it, and on Windows and macOS "Intro" and "intro"
    // are one file, so names are compared without case. An unreadable file
    // counts: it would be overwritten just the same.
    validateSave: (draft, isNew, all) =>
      isNew && all.some((s) => s.name.toLowerCase() === draft.name.toLowerCase())
        ? `A skill named "${draft.name}" already exists. Choose another name, or open that skill to edit it.`
        : null,
  });
  const { editor } = ed;
  const list = ed.list.filter((s) => s.unreadable === undefined);
  const unreadable = ed.list.filter((s) => s.unreadable !== undefined);

  return (
    <EditorLayout
      testId="skills-editor"
      asideWidth="w-44"
      title="Skills"
      newTestId="skills-new"
      onNew={ed.startNew}
      listError={ed.listError}
      listErrorTestId="skills-list-error"
      isEmpty={ed.list.length === 0}
      emptyTestId="skills-list-empty"
      emptyText='No skills yet. Click "New" or drop a .md file in ~/.edytlab/skills/.'
      list={
        <ul>
          {list.map((s) => {
            const active =
              editor.kind === "draft" && editor.content.name === s.name;
            return (
              <li key={s.name}>
                <button
                  type="button"
                  data-testid={`skills-row-${s.name}`}
                  onClick={() => ed.open(s.name)}
                  className={
                    "block w-full truncate px-2 py-1.5 text-left text-xs transition " +
                    (active
                      ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                      : "text-[var(--text-dim)] hover:bg-[var(--surface-elev-2)] hover:text-[var(--text)]")
                  }
                >
                  <div className="truncate font-mono text-[11px]">{s.name}</div>
                  <div className="truncate text-[10px] text-[var(--text-faint)]">
                    {s.trigger}
                    {!s.enabled ? " · off" : ""}
                  </div>
                </button>
              </li>
            );
          })}
          {unreadable.length > 0 ? (
            <li
              data-testid="skills-unreadable"
              className="mt-2 border-t border-[var(--border)] px-2 pt-2"
            >
              <div className="text-[10px] font-medium text-[var(--danger)]">
                Couldn't read
              </div>
              <ul>
                {unreadable.map((s) => (
                  <li
                    key={s.name}
                    data-testid={`skills-unreadable-${s.name}`}
                    title={`${s.name}.md: ${s.unreadable}`}
                    className="py-1"
                  >
                    <div className="truncate font-mono text-[11px] text-[var(--text-dim)]">
                      {s.name}.md
                    </div>
                    <div className="text-[10px] leading-snug text-[var(--text-faint)] [overflow-wrap:anywhere]">
                      {s.unreadable}
                    </div>
                    {DELETABLE_NAME.test(s.name) ? (
                      <button
                        type="button"
                        data-testid={`skills-unreadable-delete-${s.name}`}
                        aria-label={`Delete ${s.name}.md`}
                        onClick={() => void ed.remove(s.name)}
                        className="mt-0.5 text-[10px] text-[var(--text-dim)] underline hover:text-[var(--danger)]"
                      >
                        Delete
                      </button>
                    ) : (
                      <div
                        data-testid={`skills-unreadable-name-${s.name}`}
                        className="mt-0.5 text-[10px] leading-snug text-[var(--text-faint)]"
                      >
                        Its name has characters a skill name can't use, so
                        rename or remove it in the skills folder.
                      </div>
                    )}
                  </li>
                ))}
              </ul>
              <div className="mt-1 text-[10px] leading-snug text-[var(--text-faint)]">
                {onWeb
                  ? "Delete it to clear it; the skill's text is not kept."
                  : "Fix the file in your skills folder and reopen this list, or delete it."}
              </div>
            </li>
          ) : null}
        </ul>
      }
    >
      <EditorBody
        editor={editor}
        emptyTestId="skills-editor-empty"
        emptyClassName="flex h-full flex-col items-center justify-center gap-1 rounded-md border border-dashed border-[var(--border)] px-4 text-center text-xs text-[var(--text-faint)]"
        empty={
          <>
            <span>Select a skill or click "New" to create one.</span>
            <span
              data-testid="skills-bundled-note"
              className="max-w-sm text-[11px]"
            >
              Skills that come with edytlab are updated when a release changes
              them, unless you have edited them.
            </span>
          </>
        }
        form={(d) => (
          // Keyed by the editing session: the form holds the keywords as typed.
          <SkillForm key={d.formKey} content={d.content} isNew={d.isNew} onChange={ed.change} />
        )}
      />
      <EditorFooter
        prefix="skills"
        editor={editor}
        status={ed.status}
        saving={ed.saving}
        nameOf={(c) => c.name}
        onDelete={() => void ed.remove()}
        onSave={() => void ed.save()}
      />
    </EditorLayout>
  );
}

interface SkillFormProps {
  content: SkillContent;
  isNew: boolean;
  onChange: (c: SkillContent) => void;
}

function SkillForm({ content, isNew, onChange }: SkillFormProps) {
  // The raw text, as the profile editor's tools field keeps it: a value
  // joined back from the parsed list loses the comma or space just typed.
  const [keywordsText, setKeywordsText] = useState(content.keywords.join(", "));

  return (
    <div className="flex flex-1 flex-col gap-2 overflow-y-auto pr-1">
      <NameRow
        prefix="skills"
        value={content.name}
        locked={!isNew}
        placeholder="mixing-glossary"
        onChange={(name) => onChange({ ...content, name })}
      />
      <DescriptionRow
        prefix="skills"
        value={content.description}
        onChange={(description) => onChange({ ...content, description })}
      />
      <Row label="Trigger">
        <select
          data-testid="skills-trigger"
          value={content.trigger}
          onChange={(e) =>
            onChange({
              ...content,
              trigger: e.target.value as SkillContent["trigger"],
            })
          }
          className="field w-full px-2 py-1 text-xs outline-none transition"
        >
          <option value="always">always</option>
          <option value="keywords">keywords</option>
          <option value="regex">regex</option>
        </select>
      </Row>
      {content.trigger === "keywords" ? (
        <Row label="Keywords (comma-separated)">
          <input
            {...IDENTIFIER_INPUT}
            type="text"
            data-testid="skills-keywords"
            value={keywordsText}
            onChange={(e) => {
              setKeywordsText(e.target.value);
              onChange({
                ...content,
                keywords: e.target.value
                  .split(",")
                  .map((w) => w.trim())
                  .filter(Boolean),
              });
            }}
            placeholder="mix, sidechain, bus"
            className="field w-full px-2 py-1 font-mono text-xs outline-none transition"
          />
        </Row>
      ) : null}
      {content.trigger === "regex" ? (
        <Row label="Pattern (Rust regex syntax)">
          <input
            {...IDENTIFIER_INPUT}
            type="text"
            data-testid="skills-pattern"
            value={content.pattern}
            onChange={(e) =>
              onChange({ ...content, pattern: e.target.value })
            }
            placeholder="[0-9]+\\s*db"
            className="field w-full px-2 py-1 font-mono text-xs outline-none transition"
          />
        </Row>
      ) : null}
      <Row label="Enabled">
        <label className="flex items-center gap-1.5 text-xs text-[var(--text-dim)]">
          <input
            type="checkbox"
            data-testid="skills-enabled"
            checked={content.enabled}
            onChange={(e) =>
              onChange({ ...content, enabled: e.target.checked })
            }
          />
          on
        </label>
      </Row>
      <BodyRow
        label="Body"
        prefix="skills"
        value={content.body}
        onChange={(body) => onChange({ ...content, body })}
      />
    </div>
  );
}
