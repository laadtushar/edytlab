/**
 * The browser build's sign-in page (ADR 0013 §9 row 10): nothing behind it
 * renders until the server holds a session, each Supabase token is traded
 * for one, and a refusal says why. Supabase and the server are fakes.
 */

import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { DELETE_AFTER_SIGN_IN, SignInGate } from "../components/SignInGate";
import { RELOADED_FOR_RESTART_AT, REOPEN_AFTER_RESTART, TURN_IN_FLIGHT, tabPerson } from "../lib/restartRecovery";
import { createNoticeChannel, type NoticeChannel } from "../lib/serverNotices";
import { linkError, supabaseConfig, type SupabaseAuth } from "../lib/signIn";
import {
  createServerSession,
  type AccountStatus,
  type DeleteAnswer,
  type ServerSession,
} from "../lib/transport/http";

/** A Supabase whose session the test sets with `token` and `signOut`. */
function fakeAuth() {
  let onToken: (t: string, email: string | null, userId?: string) => void = () => {};
  let onSignedOut: () => void = () => {};
  let current: string | null = null;
  const auth: SupabaseAuth & { sent: [string, string][] } = {
    sent: [],
    watch(t, s) {
      onToken = (token, email, userId) => {
        current = token;
        t(token, email, userId);
      };
      onSignedOut = () => {
        current = null;
        s();
      };
      return () => {};
    },
    currentToken: vi.fn(async () => current),
    sendLink: vi.fn(async (email: string, redirectTo: string) => {
      auth.sent.push([email, redirectTo]);
    }),
    signOut: vi.fn(async () => {}),
  };
  return {
    auth,
    token: (t: string, email: string | null = "person@example.com", userId?: string) =>
      act(() => onToken(t, email, userId)),
    signedOut: () => act(() => onSignedOut()),
  };
}

type FakeServer = ServerSession & {
  tokens: string[];
  ended: number;
  accounts: AccountStatus[];
  deletes: (DeleteAnswer | string)[];
};

/** A server; `accounts` and `deletes` are its next answers, the last one repeating. */
function fakeServer(refuse?: string): FakeServer {
  const next = <T,>(answers: T[]): T => (answers.length > 1 ? (answers.shift() as T) : answers[0]);
  const server: FakeServer = {
    tokens: [],
    ended: 0,
    accounts: [{ status: "active" }],
    deletes: [{ kind: "deleted" }],
    start: vi.fn(async (token: string) => {
      server.tokens.push(token);
      if (refuse) throw refuse;
    }),
    end: vi.fn(async () => {
      server.ended += 1;
    }),
    account: vi.fn(async () => next(server.accounts)),
    deleteAccount: vi.fn(async () => {
      const answer = next(server.deletes);
      if (typeof answer === "string") throw answer;
      return answer;
    }),
  };
  return server;
}

/** In-memory `localStorage`. */
function memoryStorage(): Pick<Storage, "getItem" | "setItem" | "removeItem"> {
  const items = new Map<string, string>();
  return {
    getItem: (k) => items.get(k) ?? null,
    setItem: (k, v) => void items.set(k, v),
    removeItem: (k) => void items.delete(k),
  };
}

/** A page with nothing going on: the recovery reloads at once. */
function quietNow(then: () => void): () => void {
  then();
  return () => {};
}

/** A Supabase access token's shape, issued to `sub`; the gate reads only `sub`. */
function tokenFor(sub: string, n = 1): string {
  const part = (o: object) => btoa(JSON.stringify(o)).replace(/=+$/, "");
  return `${part({ alg: "ES256" })}.${part({ sub, n })}.sig`;
}

function gate(
  auth: SupabaseAuth | string | null,
  server: ServerSession,
  extra: {
    notices?: NoticeChannel;
    storage?: ReturnType<typeof memoryStorage>;
    tabStorage?: ReturnType<typeof memoryStorage>;
    reload?: () => void;
    now?: () => number;
    whenQuiet?: (then: () => void) => () => void;
  } = {},
) {
  return render(
    <SignInGate
      auth={auth}
      server={server}
      redirectTo="https://app.example/"
      storage={extra.storage ?? memoryStorage()}
      tabStorage={extra.tabStorage ?? memoryStorage()}
      reload={extra.reload ?? (() => {})}
      notices={extra.notices}
      now={extra.now}
      whenQuiet={extra.whenQuiet ?? quietNow}
    >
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

  it("reloads for a new person with no sign-out between, leaving nothing of the last on screen; a renewal does not", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    const reload = vi.fn();
    render(
      <SignInGate auth={auth} server={server} redirectTo="https://app.example/" storage={memoryStorage()} reload={reload}>
        <p>the app</p>
      </SignInGate>,
    );
    token("t1", "a@example.com", "user-a");
    expect(await screen.findByText("the app")).toBeTruthy();
    // The hourly renewal: a new token, the same person.
    token("t2", "a@example.com", "user-a");
    await waitFor(() => expect(server.tokens).toEqual(["t1", "t2"]));
    expect(reload).not.toHaveBeenCalled();
    // An emailed link that replaced the session with someone else's.
    token("t3", "b@example.com", "user-b");
    expect(reload).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("the app")).toBeNull();
    // The open page never trades the new person's token: the reloaded one does.
    await new Promise((r) => setTimeout(r, 0));
    expect(server.tokens).toEqual(["t1", "t2"]);
  });

  it("after the reload, the new person is the page's first, not a change", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    const reload = vi.fn();
    render(
      <SignInGate auth={auth} server={server} redirectTo="https://app.example/" storage={memoryStorage()} reload={reload}>
        <p>the app</p>
      </SignInGate>,
    );
    token("t3", "b@example.com", "user-b");
    expect(await screen.findByText("the app")).toBeTruthy();
    expect(reload).not.toHaveBeenCalled();
    expect(server.tokens).toEqual(["t3"]);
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

  /** Supabase out of reach answers a sign-out with no sign-out event: the server's session ends anyway. */
  it("ends the server's session on Sign out even when Supabase reports no sign-out", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    gate(auth, server);
    token("t1");
    await screen.findByText("the app");
    await userEvent.click(screen.getByRole("button", { name: "Account" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Sign out" }));
    expect(await screen.findByLabelText("Email")).toBeTruthy();
    expect(auth.signOut).toHaveBeenCalled();
    await waitFor(() => expect(server.ended).toBe(1));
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

  it("keeps a waitlisted person on the waitlist screen until a check lets them in", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    server.accounts = [{ status: "waitlisted", position: 3 }, { status: "active" }];
    gate(auth, server);
    token("t1");
    expect(await screen.findByText(/number 3 in line/)).toBeTruthy();
    expect(screen.queryByText("the app")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Check again" }));
    expect(await screen.findByText("the app")).toBeTruthy();
  });

  it("checks the account again when a command is refused with 403", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    const notices = createNoticeChannel();
    server.accounts = [{ status: "active" }, { status: "waitlisted", position: 1 }];
    gate(auth, server, { notices });
    token("t1");
    await screen.findByText("the app");
    act(() => notices.report({ kind: "accountCheck" }));
    expect(await screen.findByText(/number 1 in line/)).toBeTruthy();
  });

  it("names a refused account check, such as a deleted account", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    server.account = vi.fn(async () => {
      throw "this account was deleted";
    });
    gate(auth, server);
    token("t1");
    expect((await screen.findByRole("alert")).textContent).toContain("this account was deleted");
  });

  it("shows page-wide notices over the app, and a Reload for a moved project", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    gate(auth, fakeServer(), { notices });
    token("t1");
    await screen.findByText("the app");
    act(() => notices.report({ kind: "rate", message: "too many", retryAfterSeconds: 12 }));
    expect((await screen.findByTestId("server-notice")).textContent).toContain("Wait 12 seconds");
    act(() =>
      notices.report({
        kind: "dailyLimit",
        message: "render limit reached for today: all 120 minutes are used; it resets at midnight UTC",
        limit: "render",
        resetsAt: "2026-12-22T00:00:00Z",
      }),
    );
    expect(screen.getByTestId("server-notice").textContent).toMatch(/resets at midnight UTC\. That is .+ your time\./);
    act(() => notices.report({ kind: "reload", message: "reload the page to carry on" }));
    expect(screen.getByRole("button", { name: "Reload" })).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "Dismiss notice" }));
    expect(screen.queryByTestId("server-notice")).toBeNull();
    expect(screen.getByText("the app")).toBeTruthy();
  });

  it("says the server is full, with a Reload (#1408)", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    gate(auth, fakeServer(), { notices });
    token("t1");
    await screen.findByText("the app");
    act(() => notices.report({ kind: "serverFull", retryAfterSeconds: 60 }));
    expect((await screen.findByTestId("server-notice")).textContent).toContain(
      "The server is full right now: every place is in use. Reload in 60 seconds to try again.",
    );
    expect(screen.getByRole("button", { name: "Reload" })).toBeTruthy();
  });

  it("takes the full notice down once a command is answered, and leaves other notices up", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    gate(auth, fakeServer(), { notices });
    token("t1");
    await screen.findByText("the app");
    act(() => notices.report({ kind: "serverFull", retryAfterSeconds: 60 }));
    await screen.findByTestId("server-notice");
    act(() => notices.answered());
    await waitFor(() => expect(screen.queryByTestId("server-notice")).toBeNull());
    // Any other notice stays until the person closes it.
    act(() => notices.report({ kind: "storageFull", message: "the server's storage is nearly full" }));
    await screen.findByTestId("server-notice");
    act(() => notices.answered());
    expect(screen.getByTestId("server-notice").textContent).toContain("storage is nearly full");
  });

  it("asks the app to leave room at the status bar's end for the Account button (#1365)", async () => {
    const { auth, token } = fakeAuth();
    gate(auth, fakeServer());
    token("t1");
    const app = await screen.findByText("the app");
    const room = app.closest<HTMLElement>("[style]")?.style.getPropertyValue("--account-room");
    expect(room).toBe("6.5rem");
  });

  it("says one second, not one seconds, and puts the notice above the app rather than over it (#1355)", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    gate(auth, fakeServer(), { notices });
    token("t1");
    const app = await screen.findByText("the app");
    act(() => notices.report({ kind: "rate", message: "too many", retryAfterSeconds: 1 }));
    const notice = await screen.findByTestId("server-notice");
    expect(notice.textContent).toContain("Wait 1 second, then try again.");
    // Its own row in the page's flow, before the app: never a layer pinned over the app's header.
    expect(notice.className).not.toMatch(/\b(fixed|absolute)\b/);
    expect(notice.compareDocumentPosition(app) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  /**
   * A server restart ends every server session (they live in memory), but
   * the page still holds a good Supabase session (#1352). The page reloads,
   * which trades that session again with no email, and asks the app to
   * reopen the project the person was in. It does not sign out of Supabase.
   */
  it("reloads to sign back in with the Supabase session it holds when the server's session ends", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    const server = fakeServer();
    const tabStorage = memoryStorage();
    const reload = vi.fn();
    gate(auth, server, { notices, tabStorage, reload, now: () => 5_000_000 });
    token(tokenFor("person-1"));
    await screen.findByText("the app");
    act(() => notices.report({ kind: "signedOut" }));
    act(() => notices.report({ kind: "signedOut" }));
    await waitFor(() => expect(reload).toHaveBeenCalledTimes(1));
    expect(tabStorage.getItem(REOPEN_AFTER_RESTART)).toBe("1");
    expect(auth.signOut).not.toHaveBeenCalled();
    expect(auth.sent).toEqual([]);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  /**
   * Sign out when Supabase's sign-out throws keeps its session; a call
   * already in flight then answers 401. That must not reload and trade the
   * kept session again: the person asked to be signed out.
   */
  it("does not reload to sign back in after the person signed out, even if Supabase kept its session", async () => {
    const { auth, token } = fakeAuth();
    vi.mocked(auth.signOut).mockRejectedValue(new Error("network down"));
    const notices = createNoticeChannel();
    const server = fakeServer();
    const reload = vi.fn();
    gate(auth, server, { notices, tabStorage: memoryStorage(), reload, now: () => 5_000_000 });
    token(tokenFor("person-1"));
    await screen.findByText("the app");
    await userEvent.click(screen.getByRole("button", { name: "Account" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Sign out" }));
    expect(await screen.findByLabelText("Email")).toBeTruthy();
    act(() => notices.report({ kind: "signedOut" }));
    await act(async () => {});
    await new Promise((r) => setTimeout(r, 20));
    expect(reload).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Email")).toBeTruthy();
  });

  /**
   * The reload waits for a moment it loses nothing: text typed and not sent,
   * a drag. Then it goes, and a sign-out meanwhile stops it.
   */
  it("waits for a quiet moment before reloading", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    const reload = vi.fn();
    let quiet: (() => void) | null = null;
    const stopped = vi.fn();
    const whenQuiet = (then: () => void) => {
      quiet = then;
      return stopped;
    };
    gate(auth, fakeServer(), { notices, tabStorage: memoryStorage(), reload, now: () => 5_000_000, whenQuiet });
    token(tokenFor("person-1"));
    await screen.findByText("the app");
    act(() => notices.report({ kind: "signedOut" }));
    await waitFor(() => expect(quiet).not.toBeNull());
    expect(reload).not.toHaveBeenCalled();
    act(() => quiet!());
    await waitFor(() => expect(reload).toHaveBeenCalledTimes(1));
  });

  it("asks instead of reloading when another person signed in while it waited for quiet", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    const reload = vi.fn();
    let quiet: (() => void) | null = null;
    const whenQuiet = (then: () => void) => {
      quiet = then;
      return () => {};
    };
    const tabStorage = memoryStorage();
    tabStorage.setItem(TURN_IN_FLIGHT, JSON.stringify({ text: "trim", at: 1, person: "person-1", project: "p" }));
    gate(auth, fakeServer(), { notices, tabStorage, reload, now: () => 5_000_000, whenQuiet });
    token(tokenFor("person-1"));
    await screen.findByText("the app");
    act(() => notices.report({ kind: "signedOut" }));
    await waitFor(() => expect(quiet).not.toBeNull());
    // Another tab signs in as someone else: the shared Supabase storage holds their session now.
    vi.mocked(auth.currentToken).mockResolvedValue(tokenFor("person-2"));
    act(() => quiet!());
    expect(await screen.findByText(/Your session on the server ended/)).toBeInTheDocument();
    expect(reload).not.toHaveBeenCalled();
    // The kept message goes with it.
    expect(tabStorage.getItem(TURN_IN_FLIGHT)).toBeNull();
  });

  it("forgets a kept message on sign-out", async () => {
    const { auth, token } = fakeAuth();
    const tabStorage = memoryStorage();
    gate(auth, fakeServer(), { tabStorage });
    token(tokenFor("person-1"));
    await screen.findByText("the app");
    tabStorage.setItem(TURN_IN_FLIGHT, JSON.stringify({ text: "trim", at: 1, person: "person-1", project: "p" }));
    expect(tabPerson()).toBe("person-1");
    await userEvent.click(screen.getByRole("button", { name: "Account" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Sign out" }));
    await waitFor(() => expect(tabStorage.getItem(TURN_IN_FLIGHT)).toBeNull());
    expect(tabPerson()).toBeNull();
  });

  it("stops waiting to reload when the person signs out meanwhile", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    const reload = vi.fn();
    let quiet: (() => void) | null = null;
    const stopped = vi.fn();
    const whenQuiet = (then: () => void) => {
      quiet = then;
      return stopped;
    };
    gate(auth, fakeServer(), { notices, tabStorage: memoryStorage(), reload, now: () => 5_000_000, whenQuiet });
    token(tokenFor("person-1"));
    await screen.findByText("the app");
    act(() => notices.report({ kind: "signedOut" }));
    await waitFor(() => expect(quiet).not.toBeNull());
    await userEvent.click(screen.getByRole("button", { name: "Account" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Sign out" }));
    expect(stopped).toHaveBeenCalled();
    act(() => quiet!());
    expect(reload).not.toHaveBeenCalled();
  });

  /** Supabase now holds someone else's session (another tab): this page does not trade it. */
  it("does not reload for a restart when the session Supabase holds is another person's", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    const reload = vi.fn();
    gate(auth, fakeServer(), { notices, tabStorage: memoryStorage(), reload, now: () => 5_000_000 });
    token(tokenFor("person-1"));
    await screen.findByText("the app");
    vi.mocked(auth.currentToken).mockResolvedValue(tokenFor("person-2"));
    act(() => notices.report({ kind: "signedOut" }));
    expect((await screen.findByRole("alert")).textContent).toContain("session on the server ended");
    expect(reload).not.toHaveBeenCalled();
  });

  /** A server that ends the session again right after the reload would loop: the second time, ask. */
  it("goes back to sign-in when the server's session ends again within a minute of reloading for it", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    const tabStorage = memoryStorage();
    const clock = 5_000_000;
    tabStorage.setItem(RELOADED_FOR_RESTART_AT, String(clock - 30_000));
    const reload = vi.fn();
    gate(auth, fakeServer(), { notices, tabStorage, reload, now: () => clock });
    token(tokenFor("person-1"));
    await screen.findByText("the app");
    act(() => notices.report({ kind: "signedOut" }));
    expect((await screen.findByRole("alert")).textContent).toContain("session on the server ended");
    expect(reload).not.toHaveBeenCalled();
  });

  it("goes back to sign-in when the server's session ends and Supabase holds none", async () => {
    const { auth, token } = fakeAuth();
    const notices = createNoticeChannel();
    const server = fakeServer();
    const reload = vi.fn();
    gate(auth, server, { notices, reload });
    token(tokenFor("person-1"));
    await screen.findByText("the app");
    vi.mocked(auth.currentToken).mockResolvedValue(null);
    act(() => notices.report({ kind: "signedOut" }));
    expect((await screen.findByRole("alert")).textContent).toContain("session on the server ended");
    expect(reload).not.toHaveBeenCalled();
  });

  it("deletes the account only after the word is typed, then signs out", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    gate(auth, server);
    token("t1");
    await screen.findByText("the app");
    await userEvent.click(screen.getByRole("button", { name: "Account" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Delete account…" }));
    const remove = screen.getByRole("button", { name: "Delete my account" });
    expect((remove as HTMLButtonElement).disabled).toBe(true);
    await userEvent.type(screen.getByLabelText("Type delete to confirm"), "delete");
    await userEvent.click(remove);
    expect(await screen.findByText(/its projects and its files are deleted/)).toBeTruthy();
    expect(server.deleteAccount).toHaveBeenCalledTimes(1);
    expect(auth.signOut).toHaveBeenCalled();
  });

  it("sends a fresh link when the sign-in is too old, and reopens the delete box after it", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    const storage = memoryStorage();
    let clock = 1_000_000;
    server.deletes = [{ kind: "signInAgain", message: "sign in again" }, { kind: "deleted" }];
    const view = gate(auth, server, { storage, now: () => clock });
    token("t1", "me@example.com");
    await screen.findByText("the app");
    await userEvent.click(screen.getByRole("button", { name: "Account" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Delete account…" }));
    await userEvent.type(screen.getByLabelText("Type delete to confirm"), "delete");
    await userEvent.click(screen.getByRole("button", { name: "Delete my account" }));
    expect(await screen.findByText(/We sent a new sign-in link\s+to me@example.com/)).toBeTruthy();
    expect(auth.sent).toEqual([["me@example.com", "https://app.example/"]]);
    expect(JSON.parse(storage.getItem(DELETE_AFTER_SIGN_IN) ?? "")).toEqual({ email: "me@example.com", at: clock });

    // The person comes back through the link, within the 10 minutes, in a new page.
    view.unmount();
    clock += 5 * 60 * 1000;
    const again = fakeAuth();
    gate(again.auth, server, { storage, now: () => clock });
    again.token("t2", "me@example.com");
    expect(await screen.findByRole("dialog", { name: "Delete your account" })).toBeTruthy();
    expect(storage.getItem(DELETE_AFTER_SIGN_IN)).toBeNull();
  });

  it("does not reopen the delete box for a link older than 10 minutes", async () => {
    const { auth, token } = fakeAuth();
    const storage = memoryStorage();
    storage.setItem(DELETE_AFTER_SIGN_IN, JSON.stringify({ email: "person@example.com", at: 1000 }));
    gate(auth, fakeServer(), { storage, now: () => 1000 + 11 * 60 * 1000 });
    token("t1");
    await screen.findByText("the app");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("does not reopen the delete box for someone else signing in on the same browser", async () => {
    const { auth, token } = fakeAuth();
    const storage = memoryStorage();
    storage.setItem(DELETE_AFTER_SIGN_IN, JSON.stringify({ email: "first@example.com", at: 1000 }));
    gate(auth, fakeServer(), { storage, now: () => 2000 });
    token("t1", "second@example.com");
    await screen.findByText("the app");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(storage.getItem(DELETE_AFTER_SIGN_IN)).toBeNull();
  });

  it("names a delete the server refuses and deletes nothing", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    server.deletes = ["something is still running in your account; wait for it to finish, then delete your account"];
    gate(auth, server);
    token("t1");
    await screen.findByText("the app");
    await userEvent.click(screen.getByRole("button", { name: "Account" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Delete account…" }));
    await userEvent.type(screen.getByLabelText("Type delete to confirm"), "delete");
    await userEvent.click(screen.getByRole("button", { name: "Delete my account" }));
    expect((await screen.findByRole("alert")).textContent).toContain("still running");
    expect(auth.signOut).not.toHaveBeenCalled();
    expect(screen.getByText("the app")).toBeTruthy();
  });

  it("names missing settings when the server has no session for this browser", async () => {
    const server = fakeServer();
    server.account = vi.fn(async () => {
      throw "sign in first";
    });
    gate("This build has no sign-in configured (VITE_SUPABASE_URL).", server);
    expect((await screen.findByRole("alert")).textContent).toContain("VITE_SUPABASE_URL");
    expect(screen.queryByText("the app")).toBeNull();
  });

  it("lets a build without sign-in in when the server already has a session (a dev server)", async () => {
    gate("This build has no sign-in configured (VITE_SUPABASE_URL).", fakeServer());
    expect(await screen.findByText("the app")).toBeTruthy();
  });

  it("trades a token Supabase reports twice only once, and checks the account once", async () => {
    const { auth, token } = fakeAuth();
    const server = fakeServer();
    gate(auth, server);
    token("t1");
    token("t1");
    await screen.findByText("the app");
    token("t2");
    await waitFor(() => expect(server.tokens).toEqual(["t1", "t2"]));
    expect(server.account).toHaveBeenCalledTimes(2);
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

  it("reads the account status and the delete answers", async () => {
    const answers: Response[] = [];
    const calls: [string, RequestInit][] = [];
    const session = createServerSession({
      fetch: (async (url: string, init: RequestInit) => {
        calls.push([url, init]);
        return answers.shift() as Response;
      }) as typeof fetch,
    });
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status });

    answers.push(json(200, { status: "waitlisted", position: 4 }));
    await expect(session.account()).resolves.toEqual({ status: "waitlisted", position: 4 });
    expect(calls[0][0]).toBe("/api/account");
    expect(calls[0][1].method).toBe("GET");
    answers.push(json(200, { status: "active" }));
    await expect(session.account()).resolves.toEqual({ status: "active" });
    answers.push(json(403, { error: "this account was deleted" }));
    await expect(session.account()).rejects.toBe("this account was deleted");

    answers.push(new Response(null, { status: 204 }));
    await expect(session.deleteAccount()).resolves.toEqual({ kind: "deleted" });
    expect(calls[3][0]).toBe("/api/account/delete");
    expect(calls[3][1].method).toBe("POST");
    answers.push(json(403, { error: "sign in again", signInAgain: true }));
    await expect(session.deleteAccount()).resolves.toEqual({ kind: "signInAgain", message: "sign in again" });
    answers.push(json(409, { error: "still working" }));
    await expect(session.deleteAccount()).rejects.toBe("still working");
    answers.push(json(403, { error: "forbidden" }));
    await expect(session.deleteAccount()).rejects.toBe("forbidden");
  });
});
