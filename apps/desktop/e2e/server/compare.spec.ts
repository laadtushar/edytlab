/**
 * A/B compare on the web (#1301, renders metered by #1215): from the graph,
 * compare the head with an earlier node. Both sides render on the server
 * and play from `/api/file`, and Accept B moves the head there.
 */

import { expect, test } from "@playwright/test";

import { PROJECTS, pageUrl } from "./server";
import { command, projectWithTrack, toneWav } from "./signIn";

test.use({ baseURL: pageUrl(PROJECTS) });

test("compare the head with the load from the graph, hear side B, and accept it", async ({ page }, testInfo) => {
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 3), "compare");
  // An audible edit, so the two sides differ: the gain goes down a step.
  const gained = page.waitForResponse((r) => r.url().endsWith("/api/cmd/set_track_gain"));
  await page.getByTestId("timeline-lane-gain").focus();
  await page.keyboard.press("ArrowLeft");
  expect((await gained).status()).toBe(200);
  const graph = (await command(page, "get_graph")).body as { head: string; nodes: { id: string }[] };
  expect(graph.nodes.length).toBeGreaterThanOrEqual(2);
  const edited = graph.head;

  await page.getByTestId("tab-graph").click();
  await expect(page.getByTestId("graph-bubble")).toHaveCount(graph.nodes.length);
  const prepared = page.waitForResponse((r) => r.url().endsWith("/api/cmd/prepare_compare"));
  // The comparison streams from the server's own file route. The timeline
  // stays mounted behind the Graph tab (#1458), so it loads side A as soon as
  // the compare is prepared, before the switch back: wait from here.
  const streamed = page.waitForResponse((r) => r.url().includes("/api/file") && [200, 206].includes(r.status()));
  await page.locator('[data-testid="graph-bubble"][data-is-head="false"]').first().click({ button: "right" });
  await page.getByTestId("graph-context-menu").getByText("Compare with…").click();
  const answer = await prepared;
  expect(answer.status(), await answer.text()).toBe(200);
  await expect(page.getByTestId("ab-compare-bar")).toBeVisible();
  await expect(page.getByTestId("ab-error")).toHaveCount(0);
  await expect(page.getByTestId("ab-accept-b")).toBeEnabled();

  // On the timeline the comparison plays.
  await page.getByTestId("tab-timeline").click();
  await streamed;
  await page.getByTestId("ab-side-b").click();
  await expect(page.getByTestId("ab-side-b")).toHaveAttribute("aria-pressed", "true");

  // Accept B: the head moves to the compared node, and the bar goes.
  const accepted = page.waitForResponse((r) => r.url().endsWith("/api/cmd/accept_b"));
  await page.getByTestId("ab-accept-b").click();
  expect((await accepted).status()).toBe(200);
  await expect(page.getByTestId("ab-compare-bar")).toHaveCount(0);
  const after = (await command(page, "get_graph")).body as { head: string };
  expect(after.head).not.toBe(edited);
  expect(graph.nodes.map((n) => n.id)).toContain(after.head);
});
