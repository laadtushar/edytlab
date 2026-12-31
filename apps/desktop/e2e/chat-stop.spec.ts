/**
 * Stop ends a reply that is running (#1454).
 *
 * While a turn runs, the send button becomes Stop. Pressing it asks the
 * backend to stop the turn (`stop_chat_turn`), once however often it is
 * pressed; the backend ends the turn, and the reply so far stays with a
 * note that steps which already ran are done.
 */

import { join } from "node:path";

import { fixturePath } from "./audio-fixtures";
import { deferred, nodeId, ok, projectWith, toneTrack } from "./backend";
import { expect, test } from "./fixtures";

// With `E2E_SHOTS_DIR` set, the chat is saved there before and after.
const SHOTS = process.env.E2E_SHOTS_DIR;

test("Stop ends the running reply and leaves a note", async ({ app }) => {
  await app.boot({
    ...projectWith([toneTrack()], nodeId(2)),
    render_preview: ok(fixturePath("tone3s")),
    send_message: deferred("send"),
    stop_chat_turn: ok(true),
  });
  const page = app.page;
  await expect(page.getByTestId("ruler")).toContainText("0:03");

  const box = page.getByTestId("chat-form").locator("textarea");
  await box.fill("raise the gain 3 dB");
  await box.press("Enter");
  await expect.poll(() => app.requestsFor("send_message")).toHaveLength(1);
  await app.emit("agent://text-delta", { text: "Raising the gain on track 1" });

  const stop = page.getByTestId("chat-stop");
  await expect(stop).toBeVisible();
  await expect(stop).toHaveAccessibleName("Stop the reply");
  if (SHOTS) await page.getByTestId("chat-root").screenshot({ path: join(SHOTS, "chat-stop-running.png") });

  await stop.dblclick();
  await expect.poll(() => app.requestsFor("stop_chat_turn")).toHaveLength(1);

  // The backend's answer to a stop: the reply so far is done, and the send
  // resolves.
  await app.emit("agent://done", {});
  await app.release("send", null);

  await expect(page.getByTestId("chat-stopped")).toHaveText(
    "Stopped. Steps that had already run stay done.",
  );
  await expect(page.getByTestId("chat-stop")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Send message" })).toBeVisible();
  const reply = page.getByTestId("message-bubble").and(page.locator('[data-role="assistant"]'));
  await expect(reply).toHaveText("Raising the gain on track 1");
  if (SHOTS) await page.getByTestId("chat-root").screenshot({ path: join(SHOTS, "chat-stop-stopped.png") });
  expect(await app.requestsFor("stop_chat_turn")).toHaveLength(1);
});
