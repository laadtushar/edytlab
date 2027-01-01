/**
 * SkillsEditor — CRUD smoke. The bridge is mocked so the test asserts
 * on the IPC calls the editor makes, not on disk side-effects.
 */

import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

const listSkillsMock = vi.fn();
const readSkillMock = vi.fn();
const upsertSkillMock = vi.fn();
const deleteSkillMock = vi.fn();

vi.mock("../../lib/tauri-bridge", () => ({
  listSkills: () => listSkillsMock(),
  readSkill: (name: string) => readSkillMock(name),
  upsertSkill: (name: string, content: unknown) =>
    upsertSkillMock(name, content),
  deleteSkill: (name: string) => deleteSkillMock(name),
}));

import { describeDeleteConfirmation } from "../../__tests__/deleteConfirmation";
import { SkillsEditor } from "../SkillsEditor";

const STUB = {
  name: "mix",
  description: "mixing glossary",
  trigger: "keywords" as const,
  keywords: ["mix"],
  pattern: "",
  enabled: true,
  body: "Mix terminology…",
};

describe("SkillsEditor", () => {
  beforeEach(() => {
    listSkillsMock.mockReset().mockResolvedValue([
      { name: "mix", description: "mixing glossary", trigger: "keywords: mix", enabled: true },
    ]);
    readSkillMock.mockReset().mockResolvedValue(STUB);
    upsertSkillMock.mockReset().mockResolvedValue(undefined);
    deleteSkillMock.mockReset().mockResolvedValue(undefined);
    vi.spyOn(window, "confirm").mockReturnValue(true);
  });

  it("tells the user the bundled skills are updated unless they edited them (#574)", async () => {
    render(<SkillsEditor />);
    await waitFor(() => expect(listSkillsMock).toHaveBeenCalled());

    // Before any skill is open, the pane the user lands on says so.
    const note = await screen.findByTestId("skills-bundled-note");
    expect(note.textContent).toMatch(/updated when a release changes them/);
    expect(note.textContent).toMatch(/unless you have edited them/);
  });

  it("names a skill file it could not read, with why, apart from the skills (#1368)", async () => {
    listSkillsMock.mockResolvedValue([
      { name: "mix", description: "mixing glossary", trigger: "keywords: mix", enabled: true },
      {
        name: "my-notes",
        description: "",
        trigger: "",
        enabled: false,
        unreadable: "missing `---` frontmatter delimiters",
      },
    ]);
    render(<SkillsEditor />);

    const row = await screen.findByTestId("skills-unreadable-my-notes");
    expect(row.textContent).toContain("my-notes.md");
    expect(row.textContent).toContain("missing `---` frontmatter delimiters");
    // Not offered as a skill to open.
    expect(screen.queryByTestId("skills-row-my-notes")).toBeNull();
    expect(screen.getByTestId("skills-row-mix")).toBeTruthy();
  });

  it("deletes a skill file it could not read, after confirmation (#1368)", async () => {
    const user = userEvent.setup();
    listSkillsMock.mockResolvedValue([
      { name: "my-notes", description: "", trigger: "", enabled: false, unreadable: "bad" },
    ]);
    render(<SkillsEditor />);
    await user.click(await screen.findByTestId("skills-unreadable-delete-my-notes"));
    await waitFor(() => {
      expect(deleteSkillMock).toHaveBeenCalledWith("my-notes");
    });
    expect(window.confirm).toHaveBeenCalled();
    // The list is read again, so the deleted file goes.
    await waitFor(() => {
      expect(listSkillsMock).toHaveBeenCalledTimes(2);
    });
  });

  it("offers no Delete for a file whose name delete_skill refuses (#1368)", async () => {
    listSkillsMock.mockResolvedValue([
      { name: "my notes", description: "", trigger: "", enabled: false, unreadable: "bad" },
    ]);
    render(<SkillsEditor />);
    const row = await screen.findByTestId("skills-unreadable-my notes");
    expect(row.textContent).toContain("my notes.md");
    expect(screen.queryByTestId("skills-unreadable-delete-my notes")).toBeNull();
    expect(screen.getByTestId("skills-unreadable-name-my notes").textContent).toContain(
      "rename or remove it in the skills folder",
    );
  });

  it("shows no unreadable section when every file reads", async () => {
    render(<SkillsEditor />);
    await screen.findByTestId("skills-row-mix");
    expect(screen.queryByTestId("skills-unreadable")).toBeNull();
  });

  it("lists skills on mount and opens one on click", async () => {
    const user = userEvent.setup();
    render(<SkillsEditor />);

    await waitFor(() => {
      expect(listSkillsMock).toHaveBeenCalled();
    });
    await user.click(await screen.findByTestId("skills-row-mix"));
    // On the form, not on the read: the read resolving says nothing about
    // whether React has drawn what it returned yet.
    await waitFor(() => {
      expect(
        (screen.getByTestId("skills-name") as HTMLInputElement).value,
      ).toBe("mix");
    });
    expect(readSkillMock).toHaveBeenCalledWith("mix");
  });

  it("creates a new skill via the New button + Save", async () => {
    const user = userEvent.setup();
    render(<SkillsEditor />);
    await waitFor(() => expect(listSkillsMock).toHaveBeenCalled());

    await user.click(screen.getByTestId("skills-new"));
    const name = screen.getByTestId("skills-name") as HTMLInputElement;
    await user.type(name, "ducking");

    await act(async () => {
      await user.click(screen.getByTestId("skills-save"));
    });

    await waitFor(() => {
      expect(upsertSkillMock).toHaveBeenCalled();
    });
    const [calledName, calledContent] = upsertSkillMock.mock.calls[0];
    expect(calledName).toBe("ducking");
    expect((calledContent as { name: string }).name).toBe("ducking");
  });

  it("refuses to create a skill over an existing name, whatever its case", async () => {
    const user = userEvent.setup();
    render(<SkillsEditor />);
    await waitFor(() => expect(listSkillsMock).toHaveBeenCalled());
    await screen.findByTestId("skills-row-mix");

    for (const taken of ["mix", "MIX"]) {
      await user.click(screen.getByTestId("skills-new"));
      // The second New asks before discarding the refused draft (#1459).
      await waitFor(() => expect(screen.getByTestId("skills-name")).toHaveValue(""));
      await user.type(screen.getByTestId("skills-name"), taken);
      await act(async () => {
        await user.click(screen.getByTestId("skills-save"));
      });
      expect(await screen.findByText(/already exists/i)).toBeInTheDocument();
    }
    expect(upsertSkillMock, "the existing skill would be replaced by an empty draft").not.toHaveBeenCalled();
  });

  it("deletes an existing skill after confirmation", async () => {
    const user = userEvent.setup();
    render(<SkillsEditor />);
    await waitFor(() => expect(listSkillsMock).toHaveBeenCalled());

    await user.click(await screen.findByTestId("skills-row-mix"));
    const del = await screen.findByTestId("skills-delete");

    await act(async () => {
      await user.click(del);
    });

    await waitFor(() => {
      expect(deleteSkillMock).toHaveBeenCalledWith("mix");
    });
  });

  describeDeleteConfirmation("SkillsEditor", {
    openDeleteButton: async () => {
      render(<SkillsEditor />);
      await waitFor(() => expect(listSkillsMock).toHaveBeenCalled());
      await userEvent.setup().click(await screen.findByTestId("skills-row-mix"));
      return screen.findByTestId("skills-delete");
    },
    deleteCommand: deleteSkillMock,
    deleteArgs: ["mix"],
    statusTestId: "skills-status",
  });
});

describe("SkillsEditor keywords field (#1459)", () => {
  it("keeps a comma and a space as they are typed, and saves the list", async () => {
    listSkillsMock.mockReset().mockResolvedValue([
      { name: "mix", description: "mixing glossary", trigger: "keywords: mix", enabled: true },
    ]);
    readSkillMock.mockReset().mockResolvedValue(STUB);
    upsertSkillMock.mockReset().mockResolvedValue(undefined);
    const user = userEvent.setup();
    render(<SkillsEditor />);
    await user.click(await screen.findByTestId("skills-row-mix"));
    const field = await screen.findByTestId<HTMLInputElement>("skills-keywords");

    // One key at a time: the comma and the space are lost only mid-word.
    await user.type(field, ", bus send");
    expect(field.value).toBe("mix, bus send");

    await user.click(screen.getByTestId("skills-save"));
    await waitFor(() =>
      expect(upsertSkillMock).toHaveBeenCalledWith(
        "mix",
        expect.objectContaining({ keywords: ["mix", "bus send"] }),
      ),
    );
  });
});
