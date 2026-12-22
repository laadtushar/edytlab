/**
 * The recents list in the browser (#1187): a project's `path` is an
 * opaque id there, so it is not shown, and the rows are the person's
 * projects, so there is no "remove from recent".
 */
import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("../lib/transport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/transport")>()),
  transportKind: "http",
}));

import { RecentProjects } from "../components/RecentProjects";

const ID = "0123456789abcdef0123456789abcdef";

describe("RecentProjects in the browser", () => {
  it("shows the name, not the id, and offers no remove", () => {
    render(
      <RecentProjects
        projects={[{ path: ID, name: "Episode 1", last_opened_at: null }]}
        onOpen={vi.fn()}
        onForget={vi.fn()}
      />,
    );
    expect(screen.getByText("Episode 1")).toBeInTheDocument();
    expect(screen.queryByText(ID)).toBeNull();
    expect(screen.queryByLabelText(/Remove .* from recent projects/)).toBeNull();
  });
});
