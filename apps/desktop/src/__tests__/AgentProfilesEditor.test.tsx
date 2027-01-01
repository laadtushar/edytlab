/**
 * The profile editor had three defects that all shared a shape: the form
 * accepted input, reported success, and stored something other than what
 * the user meant.
 *
 * Found by an audit pass over the components that had no tests. Each of
 * these was demonstrated against the original before being fixed.
 */

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const listAgentProfiles = vi.fn();
const readAgentProfile = vi.fn();
const upsertAgentProfile = vi.fn();
const deleteAgentProfile = vi.fn();
const getActiveAgentProfile = vi.fn();
const setActiveAgentProfile = vi.fn();

vi.mock("../lib/tauri-bridge", () => ({
  listAgentProfiles: (...a: unknown[]) => listAgentProfiles(...a),
  readAgentProfile: (...a: unknown[]) => readAgentProfile(...a),
  upsertAgentProfile: (...a: unknown[]) => upsertAgentProfile(...a),
  deleteAgentProfile: (...a: unknown[]) => deleteAgentProfile(...a),
  getActiveAgentProfile: (...a: unknown[]) => getActiveAgentProfile(...a),
  setActiveAgentProfile: (...a: unknown[]) => setActiveAgentProfile(...a),
}));

import { AgentProfilesEditor } from "../components/AgentProfilesEditor";
import { describeDeleteConfirmation } from "./deleteConfirmation";
import { held } from "./held";

beforeEach(() => {
  vi.clearAllMocks();
  listAgentProfiles.mockResolvedValue([
    { name: "precision", description: "careful edits" },
  ]);
  readAgentProfile.mockResolvedValue({
    name: "precision",
    description: "careful edits",
    model: null,
    tools: null,
    body: "Be careful.",
  });
  getActiveAgentProfile.mockResolvedValue(null);
  upsertAgentProfile.mockResolvedValue(undefined);
});

async function openNewProfileForm() {
  render(<AgentProfilesEditor />);
  await screen.findByText("precision");
  fireEvent.click(screen.getByText("New"));
  return screen.getByTestId("profiles-name") as HTMLInputElement;
}

describe("AgentProfilesEditor", () => {
  /**
   * The field is documented "comma-separated", and a comma could not be
   * typed into it.
   *
   * It was a controlled input whose value was `tools.join(", ")` while
   * every keystroke re-parsed with `.filter(Boolean)`. That filter drops
   * the empty segment a fresh comma creates, so React restored the joined
   * value and the comma vanished.
   */
  it("lets a comma survive being typed into the tools whitelist", async () => {
    await openNewProfileForm();
    const tools = screen.getByTestId("profiles-tools") as HTMLInputElement;

    // The moment that breaks: a trailing comma, which is what exists for
    // one keystroke every time someone types a separator. Setting the
    // whole string at once does NOT reproduce it — the parse round-trips
    // cleanly — which is why this asserts on the intermediate state.
    fireEvent.change(tools, { target: { value: "load," } });

    expect(
      tools.value,
      "the old field parsed and re-joined on every keystroke, and " +
        "`.filter(Boolean)` dropped the empty segment, so the comma was " +
        "erased as fast as it was typed",
    ).toBe("load,");

    fireEvent.change(tools, { target: { value: "load, gain" } });
    expect(tools.value).toBe("load, gain");
  });

  it("saves the whitelist as separate tools, not one joined name", async () => {
    const name = await openNewProfileForm();
    fireEvent.change(name, { target: { value: "new-profile" } });
    fireEvent.change(screen.getByTestId("profiles-tools"), {
      target: { value: "load, gain, reverb" },
    });
    fireEvent.click(screen.getByText("Save"));

    await waitFor(() => expect(upsertAgentProfile).toHaveBeenCalled());
    const [, content] = upsertAgentProfile.mock.calls[0];
    expect(content.tools).toEqual(["load", "gain", "reverb"]);
  });

  /**
   * Creating a profile over an existing name overwrote it and said
   * "Saved." The backend upsert is unconditional by design — it is the
   * same call the edit path uses — so the create path is the only layer
   * that can tell "save my edits" from "make a new one".
   */
  it("refuses to create a profile over an existing name", async () => {
    const name = await openNewProfileForm();
    fireEvent.change(name, { target: { value: "precision" } });
    fireEvent.click(screen.getByText("Save"));

    await screen.findByText(/already exists/i);
    expect(
      upsertAgentProfile,
      "the existing profile's body would have been replaced with an empty draft",
    ).not.toHaveBeenCalled();
  });

  /**
   * A model override needs both halves. An empty provider resolves to no
   * provider at all, which disables the agent once the profile is
   * activated — so a half-filled pair must not persist.
   */
  it("does not persist a model override with only the id filled in", async () => {
    const name = await openNewProfileForm();
    fireEvent.change(name, { target: { value: "new-profile" } });
    fireEvent.change(screen.getByTestId("profiles-model-id"), {
      target: { value: "claude-opus-4-7" },
    });
    fireEvent.click(screen.getByText("Save"));

    await waitFor(() => expect(upsertAgentProfile).toHaveBeenCalled());
    const [, content] = upsertAgentProfile.mock.calls[0];
    expect(
      content.model,
      'a provider of "" disables the agent when the profile is activated',
    ).toBeNull();
  });

  it("does not persist a model override with only the provider filled in", async () => {
    const name = await openNewProfileForm();
    fireEvent.change(name, { target: { value: "new-profile" } });
    fireEvent.change(screen.getByTestId("profiles-model-provider"), {
      target: { value: "anthropic" },
    });
    fireEvent.click(screen.getByText("Save"));

    await waitFor(() => expect(upsertAgentProfile).toHaveBeenCalled());
    const [, content] = upsertAgentProfile.mock.calls[0];
    expect(content.model).toBeNull();
  });

  it("persists a model override once both halves are filled", async () => {
    const name = await openNewProfileForm();
    fireEvent.change(name, { target: { value: "new-profile" } });
    fireEvent.change(screen.getByTestId("profiles-model-provider"), {
      target: { value: "anthropic" },
    });
    fireEvent.change(screen.getByTestId("profiles-model-id"), {
      target: { value: "claude-opus-4-7" },
    });
    fireEvent.click(screen.getByText("Save"));

    await waitFor(() => expect(upsertAgentProfile).toHaveBeenCalled());
    const [, content] = upsertAgentProfile.mock.calls[0];
    expect(content.model).toEqual({
      provider: "anthropic",
      id: "claude-opus-4-7",
    });
  });

  describeDeleteConfirmation("AgentProfilesEditor", {
    openDeleteButton: async () => {
      render(<AgentProfilesEditor />);
      fireEvent.click(await screen.findByText("precision"));
      return screen.findByTestId("profiles-delete");
    },
    deleteCommand: deleteAgentProfile,
    deleteArgs: ["precision"],
    statusTestId: "profiles-status",
  });
});

describe("an unsaved draft and another row (#1459)", () => {
  beforeEach(() => {
    listAgentProfiles.mockResolvedValue([
      { name: "precision", description: "careful edits" },
      { name: "loud", description: "" },
    ]);
    readAgentProfile.mockImplementation((name: string) =>
      Promise.resolve({ name, description: "", model: null, tools: null, body: `${name} body` }),
    );
  });

  async function openAndType() {
    render(<AgentProfilesEditor />);
    fireEvent.click(await screen.findByTestId("profiles-row-precision"));
    const body = await screen.findByDisplayValue("precision body");
    fireEvent.change(body, { target: { value: "typed" } });
  }

  it.each(["profiles-row-loud", "profiles-new"])(
    "is kept when the discard question is answered no (%s)",
    async (target) => {
      const confirm = vi.spyOn(window, "confirm").mockClear().mockReturnValue(false);
      await openAndType();

      fireEvent.click(screen.getByTestId(target));

      await waitFor(() =>
        expect(confirm).toHaveBeenCalledWith('Discard the unsaved changes to profile "precision"?'),
      );
      await act(async () => {});
      expect(screen.getByDisplayValue("typed")).toBeInTheDocument();
      expect(readAgentProfile).toHaveBeenCalledTimes(1);
    },
  );

  it("is dropped when the answer is yes", async () => {
    vi.spyOn(window, "confirm").mockClear().mockReturnValue(true);
    await openAndType();
    fireEvent.click(screen.getByTestId("profiles-row-loud"));
    expect(await screen.findByDisplayValue("loud body")).toBeInTheDocument();
  });

  it("is not asked about when nothing was typed, or after a save", async () => {
    const confirm = vi.spyOn(window, "confirm").mockClear().mockReturnValue(false);
    render(<AgentProfilesEditor />);
    await screen.findByText("precision");
    // A new draft nobody typed in holds nothing.
    fireEvent.click(screen.getByTestId("profiles-new"));
    fireEvent.click(screen.getByTestId("profiles-row-precision"));
    const body = await screen.findByDisplayValue("precision body");
    fireEvent.change(body, { target: { value: "typed" } });
    fireEvent.click(screen.getByTestId("profiles-save"));
    await waitFor(() => expect(screen.getByText("Saved.")).toBeInTheDocument());
    fireEvent.click(screen.getByTestId("profiles-row-loud"));
    expect(await screen.findByDisplayValue("loud body")).toBeInTheDocument();
    expect(confirm).not.toHaveBeenCalled();
  });

  it("keeps text typed while a save is in flight, as unsaved", async () => {
    const confirm = vi.spyOn(window, "confirm").mockClear().mockReturnValue(false);
    const write = held<void>();
    upsertAgentProfile.mockReturnValue(write.promise);
    await openAndType();

    fireEvent.click(screen.getByTestId("profiles-save"));
    fireEvent.change(screen.getByDisplayValue("typed"), { target: { value: "typed more" } });
    await write.resolve();

    await waitFor(() => expect(screen.getByText("Saved.")).toBeInTheDocument());
    expect(screen.getByDisplayValue("typed more")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("profiles-row-loud"));
    await waitFor(() => expect(confirm).toHaveBeenCalled());
  });
});

describe("a discarded draft with no name yet (#1459)", () => {
  it("leaves nothing of itself in the next new draft", async () => {
    vi.spyOn(window, "confirm").mockClear().mockReturnValue(true);
    await openNewProfileForm();
    fireEvent.change(screen.getByTestId("profiles-tools"), { target: { value: "load," } });
    fireEvent.click(screen.getByTestId("profiles-new"));
    await waitFor(() => expect(screen.getByTestId("profiles-tools")).toHaveValue(""));
  });
});
