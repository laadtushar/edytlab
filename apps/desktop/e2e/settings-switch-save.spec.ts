/**
 * Saving a key in Settings after switching to a provider that had none.
 *
 * Picking a provider with no stored key tells the app it is keyless (#250),
 * and the panel stays up while it is open. Save then closed the panel
 * without telling the app it had a key again, so the first-run Welcome took
 * the panel's place, over a key the keychain already held. Found on a
 * Windows runner against v0.12.0 and the v0.13.0 candidate (31 Dec); the
 * cause is in App.tsx, so every platform had it.
 */

import { DURABLE_SAVE, byArg, ok, readyToLoad } from "./backend";
import { expect, test } from "./fixtures";

test("a key saved after switching provider closes Settings, and the Welcome stays away", async ({ app }) => {
  await app.boot({
    ...readyToLoad(),
    // Ollama (keyless) is the provider in use; Anthropic has no key yet.
    get_active_provider: ok("ollama"),
    has_api_key_for: byArg("provider", { anthropic: ok(false), ollama: ok(true) }),
    // Picking a provider and saving its key are both this one command.
    save_provider_settings: ok(DURABLE_SAVE),
  });
  const page = app.page;

  await page.getByTestId("open-settings-button").click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings).toBeVisible();
  await expect(page.getByTestId("settings-provider-ollama")).toBeChecked();

  await page.locator("label", { has: page.getByTestId("settings-provider-anthropic") }).click();
  await expect(settings).toContainText("has no API key stored");
  await page.getByTestId("settings-key-input").fill("sk-ant-made-up-test-key");
  await page.screenshot({ path: test.info().outputPath("1-key-typed.png") });
  await page.getByTestId("settings-save-button").click();

  await expect(page.getByTestId("settings")).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Welcome to edytlab" })).toHaveCount(0);
  await page.screenshot({ path: test.info().outputPath("2-after-save.png") });
  const saves = await app.requestsFor("save_provider_settings");
  expect(saves.at(-1)).toMatchObject({ provider: "anthropic", key: "sk-ant-made-up-test-key" });
});
