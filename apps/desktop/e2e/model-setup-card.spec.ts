/**
 * The card under a `transcribe`, `diarize` or `separate_stems` call that could
 * not run because its model is not set up (#384, #1398), in a real browser.
 *
 * jsdom cannot see where the card is drawn or that its button takes the user
 * to the row that fixes it. The backend never sends the window a tool's error
 * text: it turns the marker that begins `transcribe`'s error into a view on
 * `agent://tool-call-end` (`ai::ToolView::ModelSetup`, from
 * the tool's own `Tool::view`), so this raises that event as the backend
 * does and checks what the window draws from it. The assistant's words,
 * whatever they are, draw nothing.
 *
 * Nothing here downloads: the card sends the user to Settings, and the only
 * thing that downloads is the button in a model's row, which this spec does
 * not press.
 */

import { fixturePath } from "./audio-fixtures";
import {
  deferred,
  nodeId,
  ok,
  projectWith,
  speechModelCommands,
  toneTrack,
} from "./backend";
import { expect, test, type App } from "./fixtures";

test.use({ viewport: { width: 1280, height: 800 } });

const HEAD = nodeId(2);

async function askToTranscribe(app: App) {
  await askFor(app, "transcribe", "transcribe track 0");
}

async function askFor(app: App, tool: string, message: string) {
  await app.boot({
    ...projectWith([toneTrack()], HEAD),
    ...speechModelCommands(),
    render_preview: ok(fixturePath("tone3s")),
    // Held open for the whole turn, as in the real app.
    send_message: deferred("send"),
  });
  const page = app.page;
  await expect(page.getByTestId("ruler")).toContainText("0:03");
  const box = page.getByTestId("chat-form").locator("textarea");
  await box.fill(message);
  await box.press("Enter");
  await expect.poll(() => app.requestsFor("send_message")).toHaveLength(1);
  await app.emit("agent://tool-call", { name: tool, id: "t1" });
  await expect(page.getByTestId("tool-badge")).toHaveAttribute("data-status", "running");
}

test("a speech model that is not downloaded is a card under the call, and Open Settings shows the row that fixes it", async ({
  app,
}) => {
  await askToTranscribe(app);
  const page = app.page;

  await app.emit("agent://tool-call-end", {
    id: "t1",
    ok: false,
    not_run: false,
    view: { type: "model_setup", model: "speech", problem: "model_not_downloaded" },
  });
  const card = page.getByTestId("model-setup-card");
  await expect(card).toBeVisible();
  await expect(card).toContainText("The speech model is not downloaded");
  await expect(card).toContainText("Settings → Account");
  await expect(card).not.toContainText(/install/i);
  // It is under the call's badge, in the same column.
  const badge = await page.getByTestId("tool-badge").boundingBox();
  const cardBox = await card.boundingBox();
  expect(cardBox!.y).toBeGreaterThan(badge!.y);

  // Nothing has been asked for yet: the card downloads nothing.
  expect(await app.requestsFor("download_ml_model")).toEqual([]);

  await page.getByTestId("model-setup-open-settings").click();
  await expect(page.getByTestId("settings-card")).toBeVisible();
  const row = page.getByTestId("settings-speech-model");
  await expect(row).toBeVisible();
  await expect(row).toHaveAttribute("data-state", "not_downloaded");
  await expect(page.getByTestId("speech-model-download")).toBeVisible();
  // "Visible" does not mean on screen: the row is the last thing on a tall
  // Account tab, inside a body that scrolls, and used to be left below the
  // fold. The card says to press Download beside it, so it must be in view.
  await expectInView(page, "speech-model-download");
  // Opening Settings from the card is not pressing Download.
  expect(await app.requestsFor("download_ml_model")).toEqual([]);
  await app.release("send", null);
});

/** The element's box lies inside the box of Settings' scrolling body. */
async function expectInView(page: App["page"], testId: string) {
  await expect
    .poll(async () => {
      const body = await page.getByTestId("settings-body").boundingBox();
      const el = await page.getByTestId(testId).boundingBox();
      if (!body || !el) return "no box";
      return el.y >= body.y - 1 && el.y + el.height <= body.y + body.height + 1
        ? "in view"
        : `below the fold: ${Math.round(el.y)}..${Math.round(el.y + el.height)} in a body of ${Math.round(body.y)}..${Math.round(body.y + body.height)}`;
    })
    .toBe("in view");
}

test("opening Settings from the gear starts at the top of Account, not at the row", async ({
  app,
}) => {
  await app.boot({
    ...projectWith([toneTrack()], HEAD),
    ...speechModelCommands(),
    render_preview: ok(fixturePath("tone3s")),
  });
  const page = app.page;
  await expect(page.getByTestId("ruler")).toContainText("0:03");
  await page.getByTestId("open-settings-button").click();
  await expect(page.getByTestId("settings-speech-model")).toBeVisible();
  expect(await page.getByTestId("settings-body").evaluate((el) => el.scrollTop)).toBe(0);
});

test("the assistant's words about the model draw no card", async ({ app }) => {
  await askToTranscribe(app);
  const page = app.page;

  // The call failed for a reason that is not a setup problem...
  await app.emit("agent://tool-call-end", { id: "t1", ok: false, not_run: false });
  // ...and the assistant says what the old card was searched for.
  await app.emit("agent://text-delta", {
    text: "The speech model is not downloaded. Whisper model not found: set WHISPER_MODEL_PATH.",
  });
  await app.emit("agent://done", {});

  await expect(
    page.getByTestId("message-bubble").filter({ hasText: "Whisper model not found" }),
  ).toBeVisible();
  await expect(page.getByTestId("model-setup-card")).toHaveCount(0);
  await expect(page.getByTestId("tool-badge")).toHaveAttribute("data-status", "error");
  await app.release("send", null);
});

test("a build with no runtime gets its card without a Settings button", async ({ app }) => {
  await askToTranscribe(app);
  const page = app.page;

  await app.emit("agent://tool-call-end", {
    id: "t1",
    ok: false,
    not_run: false,
    view: { type: "model_setup", model: "speech", problem: "runtime_unavailable" },
  });
  const card = page.getByTestId("model-setup-card");
  await expect(card).toContainText("ORT_DYLIB_PATH");
  await expect(page.getByTestId("model-setup-open-settings")).toHaveCount(0);
  await app.release("send", null);
});

for (const c of [
  {
    tool: "diarize",
    ask: "who speaks when on track 0?",
    model: "speaker",
    row: "speaker-model",
    title: "The speaker model is not downloaded",
  },
  {
    tool: "separate_stems",
    ask: "split track 0 into stems",
    model: "stem",
    row: "stem-model",
    title: "The stem model is not downloaded",
  },
] as const) {
  test(`a ${c.model} model that is not downloaded is a card under ${c.tool}, and Open Settings shows its own row (#1398)`, async ({
    app,
  }) => {
    await askFor(app, c.tool, c.ask);
    const page = app.page;

    await app.emit("agent://tool-call-end", {
      id: "t1",
      ok: false,
      not_run: false,
      view: { type: "model_setup", model: c.model, problem: "model_not_downloaded" },
    });
    const card = page.getByTestId("model-setup-card");
    await expect(card).toBeVisible();
    await expect(card).toHaveAttribute("data-model", c.model);
    await expect(card).toContainText(c.title);
    await expect(card).not.toContainText(/speech|install/i);
    expect(await app.requestsFor("download_ml_model")).toEqual([]);

    await page.getByTestId("model-setup-open-settings").click();
    await expect(page.getByTestId("settings-card")).toBeVisible();
    const row = page.getByTestId(`settings-${c.row}`);
    await expect(row).toBeVisible();
    await expect(row).toHaveAttribute("data-state", "not_downloaded");
    // The stem row is the last model row on a tall tab: it must be scrolled
    // to, not left below the fold.
    await expectInView(page, `${c.row}-download`);
    expect(await app.requestsFor("download_ml_model")).toEqual([]);
    await app.release("send", null);
  });
}
