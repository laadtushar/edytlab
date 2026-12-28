/**
 * The browser's project picker (#1187): Open lists the person's projects
 * and makes new ones, New and Save As only make one, and
 * `pickProjectDirectory` answers with the picked id, or null on Cancel.
 */
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("../lib/transport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/transport")>()),
  transportKind: "http",
}));

const bridge = vi.hoisted(() => ({
  listRecentProjects: vi.fn(),
  createProject: vi.fn(),
}));
vi.mock("../lib/tauri-bridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/tauri-bridge")>()),
  listRecentProjects: bridge.listRecentProjects,
  createProject: bridge.createProject,
}));

import { ProjectPickerModal, WebProjectPicker } from "../components/ProjectPickerModal";
import { pickProjectDirectory } from "../lib/projectPicker";

const ID_A = "0123456789abcdef0123456789abcdef";
const ID_NEW = "fedcba9876543210fedcba9876543210";

afterEach(() => {
  vi.clearAllMocks();
});

describe("ProjectPickerModal", () => {
  it("lists the person's projects for Open and picks one by id", async () => {
    bridge.listRecentProjects.mockResolvedValue([
      { path: ID_A, name: "Episode 1", last_opened_at: "2026-12-21T10:00:00Z" },
    ]);
    const onPick = vi.fn();
    render(<ProjectPickerModal open purpose="open" onPick={onPick} onClose={vi.fn()} />);
    expect(screen.getByRole("dialog", { name: "Open project" })).toBeInTheDocument();
    await userEvent.click(await screen.findByText("Episode 1"));
    expect(onPick).toHaveBeenCalledWith(ID_A);
    expect(screen.queryByText(ID_A)).toBeNull();
  });

  it("says so when there are no projects yet", async () => {
    bridge.listRecentProjects.mockResolvedValue([]);
    render(<ProjectPickerModal open purpose="open" onPick={vi.fn()} onClose={vi.fn()} />);
    expect(await screen.findByText(/no projects yet/)).toBeInTheDocument();
  });

  it("makes a new project from a name and picks its id", async () => {
    bridge.createProject.mockResolvedValue({ path: ID_NEW, name: "Pilot" });
    const onPick = vi.fn();
    render(<ProjectPickerModal open purpose="new" onPick={onPick} onClose={vi.fn()} />);
    const create = screen.getByRole("button", { name: "Create" });
    expect(create).toBeDisabled();
    await userEvent.type(screen.getByLabelText("Project name"), "  Pilot  ");
    await userEvent.click(create);
    expect(bridge.createProject).toHaveBeenCalledWith("Pilot");
    await waitFor(() => expect(onPick).toHaveBeenCalledWith(ID_NEW));
    expect(bridge.listRecentProjects).not.toHaveBeenCalled();
  });

  it("asks Save As only for a new project's name, never an existing one", async () => {
    render(<ProjectPickerModal open purpose="saveAs" onPick={vi.fn()} onClose={vi.fn()} />);
    expect(screen.getByRole("dialog", { name: "Save a copy as" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save copy" })).toBeInTheDocument();
    expect(bridge.listRecentProjects).not.toHaveBeenCalled();
  });

  it("shows the server's refusal and stays open", async () => {
    bridge.createProject.mockRejectedValue(new Error("your storage is full"));
    const onPick = vi.fn();
    render(<ProjectPickerModal open purpose="new" onPick={onPick} onClose={vi.fn()} />);
    await userEvent.type(screen.getByLabelText("Project name"), "Big");
    await userEvent.click(screen.getByRole("button", { name: "Create" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("your storage is full");
    expect(onPick).not.toHaveBeenCalled();
  });
});

describe("pickProjectDirectory in the browser", () => {
  it("answers with the id picked in the mounted picker", async () => {
    bridge.listRecentProjects.mockResolvedValue([{ path: ID_A, name: "Episode 1" }]);
    render(<WebProjectPicker />);
    let picked: Promise<string | null> = Promise.resolve(null);
    act(() => {
      picked = pickProjectDirectory("open");
    });
    await userEvent.click(await screen.findByText("Episode 1"));
    await expect(picked).resolves.toBe(ID_A);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("answers null on Cancel", async () => {
    render(<WebProjectPicker />);
    let picked: Promise<string | null> = Promise.resolve("unset");
    act(() => {
      picked = pickProjectDirectory("new");
    });
    await userEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    await expect(picked).resolves.toBeNull();
  });

  it("refuses when no picker is mounted", async () => {
    await expect(pickProjectDirectory("open")).rejects.toThrow(/not ready/);
  });
});
