// @vitest-environment node
/**
 * The launch-time key question: the web waits out a refusal the notice row
 * already shows instead of saying it again in a red banner (#1374); the
 * desktop reports a keychain it cannot read at once (#394).
 */

import { describe, expect, it, vi } from "vitest";

import { WEB_KEY_CHECK_WAITS_MS, askForStoredKey } from "../lib/keyCheck";

const refused = "too many requests; slow down and try again";

describe("askForStoredKey", () => {
  it("on the web, asks again after a refusal and answers with no failure to show", async () => {
    const ask = vi.fn().mockRejectedValueOnce(refused).mockResolvedValueOnce(true);
    const sleeps: number[] = [];
    const onWaiting = vi.fn();
    await expect(
      askForStoredKey(ask, { web: true, onWaiting, sleep: async (ms) => void sleeps.push(ms) }),
    ).resolves.toBe(true);
    expect(sleeps).toEqual([10_000]);
    expect(onWaiting).toHaveBeenCalledTimes(1);
  });

  it("on the web, gives the last failure only after every wait", async () => {
    const ask = vi.fn().mockRejectedValue(refused);
    const sleeps: number[] = [];
    await expect(askForStoredKey(ask, { web: true, sleep: async (ms) => void sleeps.push(ms) })).rejects.toBe(
      refused,
    );
    expect(sleeps).toEqual(WEB_KEY_CHECK_WAITS_MS);
    expect(ask).toHaveBeenCalledTimes(WEB_KEY_CHECK_WAITS_MS.length + 1);
  });

  it("stops asking once the page has gone", async () => {
    let gone = false;
    const ask = vi.fn().mockRejectedValue(refused);
    await expect(
      askForStoredKey(ask, {
        web: true,
        cancelled: () => gone,
        sleep: async () => {
          gone = true;
        },
      }),
    ).rejects.toBe(refused);
    expect(ask).toHaveBeenCalledTimes(1);
  });

  it("on the desktop, a keychain it cannot read fails at once", async () => {
    const ask = vi.fn().mockRejectedValue("keychain locked");
    const sleep = vi.fn();
    await expect(askForStoredKey(ask, { web: false, sleep })).rejects.toBe("keychain locked");
    expect(ask).toHaveBeenCalledTimes(1);
    expect(sleep).not.toHaveBeenCalled();
  });
});
