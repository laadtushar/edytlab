/**
 * The browser build's sign-in page (ADR 0013 §9 row 10): nothing behind it
 * renders until the server holds a session, each Supabase token is traded
 * for one, and a refusal says why. Supabase and the server are fakes.
 */

import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { SignInGate } from "../components/SignInGate";
import { linkError, supabaseConfig, type SupabaseAuth } from "../lib/signIn";
import { createServerSession, type ServerSession } from "../lib/transport/http";

/** A Supabase whose session the test sets with `token` and `signOut`. */
function fakeAuth() {
  let onToken: (t: string) => void = () => {};
  let onSignedOut: () => void = () => {};
  const auth: SupabaseAuth & { sent: [string, string][] } = {
    sent: [],
    watch(t, s) {
      onToken = t;
      onSignedOut = s;
      return () => {};
    },
    sendLink: vi.fn(async (email: string, redirectTo: string) => {
      auth.sent.push([email, redirectTo]);
    }),
    signOut: vi.fn(async () => {}),
  };
  return {
    auth,
    token: (t: string) => act(() => onToken(t)),
    signedOut: () => act(() => onSignedOut()),
  };
}

function fakeServer(refuse?: string): ServerSession & { tokens: string[]; ended: number } {
  const server = {
    tokens: [] as string[],
    ended: 0,
    start: vi.fn(async (token: string) => {
      server.tokens.push(token);
      if (refuse) throw refuse;
    }),
    end: vi.fn(async () => {
      server.ended += 1;
    }),
  };
  return server;
}

function gate(auth: SupabaseAuth | string | null, server: ServerSession) {
  return render(
    <SignInGate auth={auth} server={server} redirectTo="https://app.example/">
      <p>the app</p>
    </SignInGate>,
  );
}

describe("SignInGate", () => {
  it("shows the app only once the server takes the token, and renews on refresh", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    gate(auth, server);
    expect(screen.queryByText("the app")).toBeNull();
    token("t1");
    expect(await screen.findByText("the app")).toBeTruthy();
    token("t2");
    await waitFor(() => expect(server.tokens).toEqual(["t1", "t2"]));
  });

  it("sends an email link when signed out", async () => {
    const { auth, signedOut } = fakeAuth();
    gate(auth, fakeServer());
    signedOut();
    await userEvent.type(await screen.findByLabelText("Email"), "person@example.com");
    await userEvent.click(screen.getByRole("button", { name: "Email me a sign-in link" }));
    expect(await screen.findByText(/We sent a sign-in link to person@example.com/)).toBeTruthy();
    expect(auth.sent).toEqual([["person@example.com", "https://app.example/"]]);
  });

  it("says why when the server refuses, and keeps the app hidden", async () => {
    const { auth, token } = fakeAuth();
    gate(auth, fakeServer("the sign-in was not accepted"));
    token("bad");
    expect((await screen.findByRole("alert")).textContent).toContain("the sign-in was not accepted");
    expect(screen.queryByText("the app")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Sign in again" }));
    expect(auth.signOut).toHaveBeenCalled();
    expect(await screen.findByLabelText("Email")).toBeTruthy();
  });

  it("ends the server's session when Supabase signs out", async () => {
    const { auth, token, signedOut } = fakeAuth();
    const server = fakeServer();
    gate(auth, server);
    token("t1");
    await screen.findByText("the app");
    signedOut();
    await waitFor(() => expect(server.ended).toBe(1));
  });

  it("names missing settings instead of a form", async () => {
    gate("This build has no sign-in configured (VITE_SUPABASE_URL).", fakeServer());
    expect((await screen.findByRole("alert")).textContent).toContain("VITE_SUPABASE_URL");
  });
});

describe("linkError", () => {
  it("names a rate limit plainly and passes other messages through", () => {
    for (const e of [
      { status: 429, message: "x" },
      { code: "over_email_send_rate_limit", message: "x" },
    ]) {
      expect(linkError(e)).toMatch(/Too many sign-in emails/);
    }
    expect(linkError({ code: "captcha_failed", message: "x" })).toMatch(/not a bot/);
    expect(linkError({ status: 400, message: "Invalid email" })).toBe("Invalid email");
  });
});

describe("supabaseConfig", () => {
  it("reads both settings and names what is missing", () => {
    expect(
      supabaseConfig({
        VITE_SUPABASE_URL: "https://abcd.supabase.co/",
        VITE_SUPABASE_PUBLISHABLE_KEY: "sb_publishable_x",
      }),
    ).toEqual({ url: "https://abcd.supabase.co", publishableKey: "sb_publishable_x" });
    expect(supabaseConfig({ VITE_SUPABASE_URL: " " })).toEqual({
      missing: ["VITE_SUPABASE_URL", "VITE_SUPABASE_PUBLISHABLE_KEY"],
    });
  });
});

describe("createServerSession", () => {
  it("posts the token as a Bearer token and maps a refusal to its error string", async () => {
    const calls: [string, RequestInit][] = [];
    let status = 204;
    const session = createServerSession({
      fetch: (async (url: string, init: RequestInit) => {
        calls.push([url, init]);
        return status === 204
          ? new Response(null, { status })
          : new Response(JSON.stringify({ error: "the sign-in was not accepted" }), { status });
      }) as typeof fetch,
    });
    await session.start("tok");
    expect(calls[0][0]).toBe("/auth/session");
    expect(calls[0][1].method).toBe("POST");
    expect(calls[0][1].credentials).toBe("same-origin");
    expect((calls[0][1].headers as Record<string, string>).Authorization).toBe("Bearer tok");
    status = 401;
    await expect(session.start("bad")).rejects.toBe("the sign-in was not accepted");
    // A session already gone is not an error on sign-out.
    await expect(session.end()).resolves.toBeUndefined();
    expect(calls[2][0]).toBe("/api/sign-out");
  });
});
