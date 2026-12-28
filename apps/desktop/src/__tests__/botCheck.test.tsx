/**
 * The bot check on the browser build's sign-in page: Turnstile runs on the
 * check page's own origin, which posts tokens to the app (`lib/botCheck`,
 * `components/BotCheck`, `checkPage`). The security conditions it is held to
 * (2026-12-22): a sandboxed frame, exact origin and source on every message,
 * only the type and token fields read, each token used once, `reset` posted
 * to the check origin only, the check origin never the app's.
 */

import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  BotCheck,
  FRAME_SANDBOX,
  READY_TIMEOUT_MS,
} from "../components/BotCheck";
import { SignInGate } from "../components/SignInGate";
import { startCheckPage, type Turnstile } from "../checkPage/checkPage";
import { botCheckSetting, checkMessage, problemOf } from "../lib/botCheck";
import type { SupabaseAuth } from "../lib/signIn";
import type { ServerSession } from "../lib/transport/http";

const CHECK = "https://check.edytlab.example";
const APP = "https://edytlab.example";
const TOKEN = "XXXX.DUMMY.TOKEN.XXXX";

afterEach(() => {
  vi.useRealTimers();
});

describe("botCheckSetting", () => {
  it("is off with no origin, and on for a bare https origin", () => {
    expect(botCheckSetting(APP, {})).toEqual({ kind: "off" });
    expect(botCheckSetting(APP, { VITE_BOT_CHECK_ORIGIN: " " })).toEqual({
      kind: "off",
    });
    expect(botCheckSetting(APP, { VITE_BOT_CHECK_ORIGIN: CHECK })).toEqual({
      kind: "on",
      origin: CHECK,
    });
    expect(
      botCheckSetting(APP, { VITE_BOT_CHECK_ORIGIN: `${CHECK}/` }),
    ).toEqual({ kind: "on", origin: CHECK });
    expect(
      botCheckSetting(APP, { VITE_BOT_CHECK_ORIGIN: "http://localhost:8792" }),
    ).toEqual({
      kind: "on",
      origin: "http://localhost:8792",
    });
  });

  it("stops sign-in for the app's own origin, plain http or anything but an origin", () => {
    for (const bad of [
      APP,
      `${APP}/`,
      "http://check.edytlab.example",
      `${CHECK}/x`,
      `${CHECK}?a=1`,
      "check.edytlab.example",
      "https://u:p@check.example",
    ]) {
      const setting = botCheckSetting(APP, { VITE_BOT_CHECK_ORIGIN: bad });
      expect(setting.kind, bad).toBe("wrong");
    }
  });
});

describe("checkMessage", () => {
  const frame = {} as Window;
  const from = (data: unknown, origin = CHECK, source: unknown = frame) =>
    checkMessage(
      { origin, source: source as MessageEventSource, data },
      CHECK,
      frame,
    );

  it("takes a token only from the check origin and our own frame", () => {
    expect(from({ type: "token", token: TOKEN })).toEqual({
      type: "token",
      token: TOKEN,
    });
    expect(
      from({ type: "token", token: TOKEN }, "https://evil.example"),
    ).toBeNull();
    expect(from({ type: "token", token: TOKEN }, APP)).toBeNull();
    expect(
      from({ type: "token", token: TOKEN }, CHECK, {} as Window),
    ).toBeNull();
    expect(
      checkMessage(
        { origin: CHECK, source: frame, data: { type: "token", token: TOKEN } },
        CHECK,
        null,
      ),
    ).toBeNull();
  });

  it("reads only the type and token, and refuses anything shaped otherwise", () => {
    expect(
      from({ type: "token", token: TOKEN, extra: "<img onerror=x>" }),
    ).toEqual({ type: "token", token: TOKEN });
    for (const bad of [
      null,
      "token",
      [{ type: "token", token: TOKEN }],
      { type: "token" },
      { type: "token", token: 5 },
      { type: "token", token: "" },
      { type: "token", token: "has space" },
      { type: "token", token: "<script>" },
      { type: "token", token: "x".repeat(5000) },
      { type: "navigate", url: "https://evil.example" },
    ]) {
      expect(from(bad), JSON.stringify(bad)?.slice(0, 40)).toBeNull();
    }
    expect(from({ type: "error", code: "<b>" })).toEqual({
      type: "error",
      code: "unknown",
    });
  });

  it("names each failure", () => {
    expect(problemOf({ type: "error", code: "200500" })).toBe("blocked");
    expect(problemOf({ type: "error", code: "110200" })).toBe("blocked");
    expect(problemOf({ type: "error", code: "600010" })).toBe("failed");
    expect(problemOf({ type: "unsupported" })).toBe("unsupported");
    expect(problemOf({ type: "timeout" })).toBe("timeout");
    expect(problemOf({ type: "expired" })).toBeNull();
  });
});

describe("the check page", () => {
  function fakeTurnstile() {
    let options: Record<string, (...a: unknown[]) => unknown> = {};
    const turnstile: Turnstile & { resets: number; key?: unknown } = {
      resets: 0,
      render(_el, o) {
        options = o as typeof options;
        turnstile.key = o.sitekey;
        return "w1";
      },
      reset: vi.fn(() => {
        turnstile.resets += 1;
      }),
    };
    return {
      turnstile,
      fire: (name: string, ...args: unknown[]) => options[name](...args),
    };
  }

  function start() {
    const posted: [unknown, string][] = [];
    const parent = {
      postMessage: (m: unknown, o: string) => posted.push([m, o]),
    } as unknown as Window;
    let onMessage: (e: MessageEvent) => void = () => {};
    const self = {
      addEventListener: (_t: string, f: (e: MessageEvent) => void) => {
        onMessage = f;
      },
    } as unknown as Window;
    const { turnstile, fire } = fakeTurnstile();
    startCheckPage({
      siteKey: "1x00000000000000000000AA",
      appOrigin: APP,
      container: document.createElement("div"),
      parent,
      self,
      turnstile,
    });
    return {
      posted,
      turnstile,
      fire,
      parent,
      message: (e: Partial<MessageEvent>) => onMessage(e as MessageEvent),
    };
  }

  it("posts every result to the app's origin only", () => {
    const { posted, fire, turnstile } = start();
    expect(turnstile.key).toBe("1x00000000000000000000AA");
    fire("callback", TOKEN);
    fire("error-callback", 600010);
    fire("expired-callback");
    fire("timeout-callback");
    fire("unsupported-callback");
    expect(posted.map(([m]) => m)).toEqual([
      { type: "ready" },
      { type: "token", token: TOKEN },
      { type: "error", code: "600010" },
      { type: "expired" },
      { type: "timeout" },
      { type: "unsupported" },
    ]);
    expect(posted.every(([, origin]) => origin === APP)).toBe(true);
  });

  it("resets only when the app, through its own window, asks", () => {
    const { turnstile, message, parent } = start();
    message({
      origin: "https://evil.example",
      source: parent,
      data: { type: "reset" },
    });
    message({ origin: APP, source: {} as Window, data: { type: "reset" } });
    message({ origin: APP, source: parent, data: "reset" });
    expect(turnstile.resets).toBe(0);
    message({ origin: APP, source: parent, data: { type: "reset" } });
    expect(turnstile.resets).toBe(1);
  });
});

/** Post a message to the page as the check frame (or another window) would. */
function post(data: unknown, origin = CHECK, source?: Window | null) {
  const frame = screen.getByTitle(
    "Bot check by Cloudflare",
  ) as HTMLIFrameElement;
  act(() => {
    window.dispatchEvent(
      new MessageEvent("message", {
        data,
        origin,
        source: source === undefined ? frame.contentWindow : source,
      }),
    );
  });
  return frame;
}

function fakeAuth() {
  let onSignedOut: () => void = () => {};
  let onToken: (t: string, email: string | null) => void = () => {};
  const auth: SupabaseAuth & { sent: [string, string, string | undefined][] } =
    {
      sent: [],
      watch(t, s) {
        onToken = t;
        onSignedOut = s;
        return () => {};
      },
      sendLink: vi.fn(
        async (email: string, redirectTo: string, captchaToken?: string) => {
          auth.sent.push([email, redirectTo, captchaToken]);
        },
      ),
      signOut: vi.fn(async () => {}),
      currentToken: vi.fn(async () => null),
    };
  return {
    auth,
    signedOut: () => act(() => onSignedOut()),
    token: (t: string) => act(() => onToken(t, "person@example.com")),
  };
}

function fakeServer(
  deletes: ("deleted" | "signInAgain")[] = ["deleted"],
): ServerSession {
  return {
    start: vi.fn(async () => {}),
    end: vi.fn(async () => {}),
    account: vi.fn(async () => ({ status: "active" as const })),
    deleteAccount: vi.fn(async () => ({
      kind: deletes.length > 1 ? deletes.shift()! : deletes[0],
    })),
  } as unknown as ServerSession;
}

function gate(
  auth: SupabaseAuth,
  server: ServerSession,
  botCheck: string | null = CHECK,
) {
  const items = new Map<string, string>();
  return render(
    <SignInGate
      auth={auth}
      server={server}
      redirectTo="https://edytlab.example/"
      botCheck={botCheck}
      storage={{
        getItem: (k) => items.get(k) ?? null,
        setItem: (k, v) => void items.set(k, v),
        removeItem: (k) => void items.delete(k),
      }}
    >
      <p>the app</p>
    </SignInGate>,
  );
}

describe("SignInGate with the bot check", () => {
  it("frames the check page sandboxed, from its origin", async () => {
    const { auth, signedOut } = fakeAuth();
    gate(auth, fakeServer());
    signedOut();
    const frame = (await screen.findByTitle(
      "Bot check by Cloudflare",
    )) as HTMLIFrameElement;
    expect(frame.getAttribute("src")).toBe(`${CHECK}/`);
    expect(frame.getAttribute("sandbox")).toBe(FRAME_SANDBOX);
    const flags = FRAME_SANDBOX.split(" ");
    expect(flags).toContain("allow-scripts");
    expect(flags).not.toContain("allow-top-navigation");
    expect(flags).not.toContain("allow-top-navigation-by-user-activation");
    expect(flags).not.toContain("allow-forms");
  });

  it("sends the link only with a token, each token once, then asks the check for a new one", async () => {
    const { auth, signedOut } = fakeAuth();
    gate(auth, fakeServer());
    signedOut();
    await userEvent.type(
      await screen.findByLabelText("Email"),
      "person@example.com",
    );
    const send = screen.getByRole("button", {
      name: "Email me a sign-in link",
    });
    expect((send as HTMLButtonElement).disabled).toBe(true);

    // A token from anyone else does not count.
    post({ type: "token", token: TOKEN }, "https://evil.example");
    post({ type: "token", token: TOKEN }, CHECK, window);
    expect((send as HTMLButtonElement).disabled).toBe(true);

    post({ type: "token", token: TOKEN });
    expect(await screen.findByText("Bot check passed.")).toBeTruthy();
    await waitFor(() =>
      expect((send as HTMLButtonElement).disabled).toBe(false),
    );
    await userEvent.click(send);
    expect(await screen.findByText(/We sent a sign-in link/)).toBeTruthy();
    expect(auth.sent).toEqual([
      ["person@example.com", "https://edytlab.example/", TOKEN],
    ]);
    // The check is gone with the form, and its token with it.
    expect(screen.queryByTitle("Bot check by Cloudflare")).toBeNull();
  });

  it("after a refused send, the token is gone and a fresh check loads", async () => {
    const { auth, signedOut } = fakeAuth();
    vi.mocked(auth.sendLink).mockRejectedValueOnce(
      new Error("captcha protection: request disallowed"),
    );
    gate(auth, fakeServer());
    signedOut();
    await userEvent.type(
      await screen.findByLabelText("Email"),
      "person@example.com",
    );
    const first = post({ type: "token", token: TOKEN });
    const send = screen.getByRole("button", {
      name: "Email me a sign-in link",
    }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    await userEvent.click(send);
    expect((await screen.findByRole("alert")).textContent).toMatch(
      /could not be sent/,
    );
    await userEvent.click(
      screen.getByRole("button", { name: "Sign in again" }),
    );
    await userEvent.type(
      await screen.findByLabelText("Email"),
      "person@example.com",
    );
    expect(screen.getByTitle("Bot check by Cloudflare")).not.toBe(first);
    expect(
      (
        screen.getByRole("button", {
          name: "Email me a sign-in link",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
    expect(auth.sendLink).toHaveBeenCalledTimes(1);
    expect(vi.mocked(auth.sendLink).mock.calls[0][2]).toBe(TOKEN);
  });

  it("asks a mounted check page, at its origin only, for a new token on reset", () => {
    const posted: [unknown, unknown][] = [];
    const { rerender } = render(
      <BotCheck origin={CHECK} onToken={() => {}} resetCount={0} />,
    );
    const frame = screen.getByTitle(
      "Bot check by Cloudflare",
    ) as HTMLIFrameElement;
    vi.spyOn(frame.contentWindow!, "postMessage").mockImplementation(
      (m: unknown, o: unknown) => {
        posted.push([m, o]);
      },
    );
    expect(posted).toEqual([]);
    rerender(<BotCheck origin={CHECK} onToken={() => {}} resetCount={1} />);
    expect(posted).toEqual([[{ type: "reset" }, CHECK]]);
  });

  it("forgets a token that expired", async () => {
    const { auth, signedOut } = fakeAuth();
    gate(auth, fakeServer());
    signedOut();
    await userEvent.type(
      await screen.findByLabelText("Email"),
      "person@example.com",
    );
    post({ type: "token", token: TOKEN });
    post({ type: "expired" });
    expect(
      (
        screen.getByRole("button", {
          name: "Email me a sign-in link",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
  });

  it("says what blocked the check, and Try again loads it afresh", async () => {
    const { auth, signedOut } = fakeAuth();
    gate(auth, fakeServer());
    signedOut();
    await screen.findByTitle("Bot check by Cloudflare");
    post({ type: "error", code: "200500" });
    expect((await screen.findByRole("alert")).textContent).toMatch(
      /challenges\.cloudflare\.com.*ad blocker/,
    );
    post({ type: "error", code: "600010" });
    expect(screen.getByRole("alert").textContent).toMatch(/did not pass/);
    post({ type: "unsupported" });
    expect(screen.getByRole("alert").textContent).toMatch(
      /cannot run the bot check/,
    );
    const before = screen.getByTitle("Bot check by Cloudflare");
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByTitle("Bot check by Cloudflare")).not.toBe(before);
  });

  it("counts a check page that never says it loaded as blocked", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { auth, signedOut } = fakeAuth();
    gate(auth, fakeServer());
    signedOut();
    await screen.findByTitle("Bot check by Cloudflare");
    act(() => {
      vi.advanceTimersByTime(READY_TIMEOUT_MS + 10);
    });
    expect((await screen.findByRole("alert")).textContent).toMatch(
      /could not load/,
    );
  });

  it("with the check off, sends links without a token and frames nothing", async () => {
    const { auth, signedOut } = fakeAuth();
    gate(auth, fakeServer(), null);
    signedOut();
    await userEvent.type(
      await screen.findByLabelText("Email"),
      "person@example.com",
    );
    expect(screen.queryByTitle("Bot check by Cloudflare")).toBeNull();
    await userEvent.click(
      screen.getByRole("button", { name: "Email me a sign-in link" }),
    );
    await screen.findByText(/We sent a sign-in link/);
    expect(auth.sent).toEqual([
      ["person@example.com", "https://edytlab.example/", undefined],
    ]);
  });

  it("asks for the check before the fresh link that deleting needs", async () => {
    const { auth, token } = fakeAuth();
    gate(auth, fakeServer(["signInAgain"]));
    token("t1");
    await screen.findByText("the app");
    await userEvent.click(screen.getByRole("button", { name: "Account" }));
    await userEvent.click(
      screen.getByRole("menuitem", { name: "Delete account…" }),
    );
    await userEvent.type(
      screen.getByLabelText("Type delete to confirm"),
      "delete",
    );
    await userEvent.click(
      screen.getByRole("button", { name: "Delete my account" }),
    );
    const fresh = await screen.findByRole("button", {
      name: "Email me a fresh link",
    });
    expect((fresh as HTMLButtonElement).disabled).toBe(true);
    expect(auth.sent).toEqual([]);
    // The frame's listener attaches in an effect, which a slow scheduler
    // runs late: post until it is heard, as a loading check page would.
    await waitFor(() => {
      post({ type: "token", token: TOKEN });
      expect((fresh as HTMLButtonElement).disabled).toBe(false);
    });
    await userEvent.click(fresh);
    expect(
      await screen.findByText(
        /We sent a new sign-in link to person@example.com/,
      ),
    ).toBeTruthy();
    expect(auth.sent).toEqual([
      ["person@example.com", "https://edytlab.example/", TOKEN],
    ]);
  });
});
