/**
 * Live updates through the real server: the four marker commands are served,
 * and each emits `marker-changed` on the event stream (`/api/events`), which
 * the open page answers by reading the labels again (`useMarkers`). The edits
 * are made the way a second tab would make them, so the page learns of each
 * only from the stream. (The label lane is drawn over a track, and the
 * fixture has none: that waits for `batch_load`, see `README.md`.)
 */

import { expect, test } from "@playwright/test";

import { EDITOR, pageUrl } from "./server";
import { openFixture } from "./signIn";

test.use({ baseURL: pageUrl(EDITOR) });

async function cmd(page: import("@playwright/test").Page, name: string, data: object) {
  const res = await page.request.post(`/api/cmd/${name}`, {
    headers: { "Content-Type": "application/json" },
    data,
  });
  expect(res.status(), await res.text()).toBe(200);
  return res.json() as Promise<unknown>;
}

test("a label added, renamed and removed round-trips, and the open page re-reads on each", async ({
  page,
}) => {
  const { head: start } = await openFixture(page, "labels", EDITOR);
  expect(await cmd(page, "get_session_head", {})).toBe(start);
  const reread = () => page.waitForRequest((r) => r.url().endsWith("/api/cmd/list_markers"));

  let next = reread();
  const head = await cmd(page, "add_marker", { time: 1.5, name: "verse" });
  expect(head).not.toBe(start);
  await next;
  let labels = (await cmd(page, "list_markers", {})) as { id: string; name: string; time_sec: number }[];
  expect(labels).toEqual([expect.objectContaining({ name: "verse", kind: "marker", time_sec: 1.5 })]);

  next = reread();
  await cmd(page, "update_marker", { id: labels[0].id, name: "chorus" });
  await next;
  labels = (await cmd(page, "list_markers", {})) as typeof labels;
  expect(labels.map((l) => l.name)).toEqual(["chorus"]);

  next = reread();
  await cmd(page, "remove_marker", { id: labels[0].id });
  await next;
  expect(await cmd(page, "list_markers", {})).toEqual([]);
});
