/**
 * SignInGate — the browser build's sign-in page (ADR 0013 §9 row 10).
 *
 * Nothing behind it renders until the server holds a session and lets the
 * person in: every command needs one, and the app would only show a wall of
 * 401s. While Supabase has a session, each access token it hands out is
 * traded for the server's (see `lib/signIn`); then the server is asked
 * whether the account is in or on the waitlist (#1194). With no session, one
 * email field sends a sign-in link that comes back to this page.
 *
 * Once in, the gate also shows, over the app:
 * - the page-wide notices the transport reports (`lib/serverNotices`): rate
 *   and daily limits, a full server, a full disk, a tab whose project moved on;
 * - an Account button with Sign out and Delete account (#1195). The server
 *   deletes only within 10 minutes of an emailed-link sign-in, so an older
 *   sign-in gets a fresh link first and the delete box opens again when the
 *   person comes back through it.
 *
 * When the build names a bot-check origin (`lib/botCheck`), each link waits
 * for a Turnstile token from a frame on that origin, the fresh link before
 * deleting included: Supabase asks for one on every link once its CAPTCHA
 * protection is on.
 *
 * The desktop build never mounts this (`main.tsx`).
 */

import { useCallback, useEffect, useRef, useState, type CSSProperties, type FormEvent, type ReactNode } from "react";

import { BotCheck } from "./BotCheck";
import { ErrorBanner } from "./ErrorBanner";
import { botCheckSetting, type BotCheckSetting } from "../lib/botCheck";
import {
  mayReloadForRestart,
  personOf,
  setTabPerson,
  turnEnded,
  waitForQuiet,
  type TabStorage,
} from "../lib/restartRecovery";
import { loadSupabaseAuth, supabaseConfig, type SupabaseAuth } from "../lib/signIn";
import { localTime, serverNotices, type NoticeChannel, type ServerNotice } from "../lib/serverNotices";
import { serverSession, type ServerSession } from "../lib/transport/http";

type Phase =
  | { kind: "loading" }
  | { kind: "signedOut" }
  | { kind: "sending" }
  | { kind: "sent"; email: string }
  | { kind: "signedIn" }
  | { kind: "waitlisted"; position: number }
  | { kind: "deleted" }
  | { kind: "failed"; message: string };

/** Notices the gate shows as a banner; the others change the phase instead. */
type BannerNotice = Exclude<ServerNotice, { kind: "signedOut" } | { kind: "accountCheck" } | { kind: "room" }>;

/**
 * Where a delete waiting on a fresh sign-in is remembered: `{email, at}`, the
 * account it is for and when it was asked. Only that account reopens the box,
 * so on a shared browser the next person to sign in is not asked.
 */
export const DELETE_AFTER_SIGN_IN = "edytlab-delete-after-sign-in";
/** The server's window for deleting after an emailed-link sign-in. */
const DELETE_WINDOW_MS = 10 * 60 * 1000;

interface SignInGateProps {
  /** Supabase, once loaded; `null` while it loads. A string is why it cannot be. */
  auth: SupabaseAuth | string | null;
  server: ServerSession;
  /** Page-wide notices from the transport; none when left out. */
  notices?: NoticeChannel;
  /** Where the emailed link returns; the page's own address by default. */
  redirectTo?: string;
  /** The bot check's origin; `null` (the default) sends links without a token. */
  botCheck?: string | null;
  /** Where a pending delete is remembered; the page's `localStorage` by default. */
  storage?: Pick<Storage, "getItem" | "setItem" | "removeItem">;
  /** Where the reload after a server restart is marked; the page's `sessionStorage` by default. */
  tabStorage?: TabStorage;
  /** Reloads the page; `window.location.reload` by default. */
  reload?: () => void;
  now?: () => number;
  /**
   * Calls `then` at the first moment a reload loses nothing (no unsent text,
   * no drag); answers a function that stops waiting. `waitForQuiet` on the
   * page by default.
   */
  whenQuiet?: (then: () => void) => () => void;
  children: ReactNode;
}

/**
 * The default `reload`: one function, so the notices subscription and the
 * sign-in watch are not set up again each render.
 */
function reloadPage() {
  window.location.reload();
}

/** The default `whenQuiet`, defined once for the same reason. */
function whenPageQuiet(then: () => void): () => void {
  return waitForQuiet(document, then);
}

/** Storage that may be missing or refuse (private windows): a failure is no pending delete. */
function safely<T>(f: () => T, fallback: T): T {
  try {
    return f();
  } catch {
    return fallback;
  }
}

export function SignInGate({
  auth,
  server,
  notices,
  redirectTo,
  botCheck = null,
  storage = safely(() => window.localStorage, undefined),
  tabStorage = safely(() => window.sessionStorage, undefined),
  reload = reloadPage,
  now = Date.now,
  whenQuiet = whenPageQuiet,
  children,
}: SignInGateProps) {
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [email, setEmail] = useState("");
  const [banner, setBanner] = useState<BannerNotice | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [accountOpen, setAccountOpen] = useState(false);
  /** The bot check's token for the next link; each is good for one. */
  const [checkToken, setCheckToken] = useState<string | null>(null);
  /** Bumped once a token is used, so the check fetches the next. */
  const [checkResets, setCheckResets] = useState(0);
  /** The signed-in account's address, from Supabase, for a fresh link before deleting. */
  const accountEmail = useRef<string | null>(null);
  /** Set by Sign out until the next sign-in: a 401 after it is not a restart to recover from. */
  const signedOutOnPurpose = useRef(false);
  /** Whose token this page traded last: a restart recovers only that person. */
  const tradedPerson = useRef<string | null>(null);
  /** Stops a recovery that waits for a quiet moment. */
  const stopWaiting = useRef<(() => void) | null>(null);
  const link = redirectTo ?? window.location.origin + window.location.pathname;

  /** Whether this account asked to delete before a fresh sign-in, still inside the server's window. */
  const takePendingDelete = useCallback((): boolean => {
    if (!storage) return false;
    const saved = safely(() => storage.getItem(DELETE_AFTER_SIGN_IN), null);
    safely(() => storage.removeItem(DELETE_AFTER_SIGN_IN), undefined);
    const pending = safely(() => JSON.parse(saved ?? "null") as { email?: unknown; at?: unknown } | null, null);
    const email = accountEmail.current;
    return (
      email !== null &&
      pending?.email === email &&
      typeof pending.at === "number" &&
      now() - pending.at < DELETE_WINDOW_MS
    );
  }, [storage, now]);

  /** Ask the server whether the account is in; waitlisted people wait on their own screen. */
  const checkAccount = useCallback(
    async (live: () => boolean) => {
      try {
        const account = await server.account();
        if (!live()) return;
        if (account.status === "waitlisted") {
          setPhase({ kind: "waitlisted", position: account.position });
          return;
        }
        setPhase({ kind: "signedIn" });
        if (takePendingDelete()) setDeleting(true);
      } catch (error) {
        if (live()) setPhase({ kind: "failed", message: String(error) });
      }
    },
    [server, takePendingDelete],
  );

  useEffect(() => {
    if (auth === null) return;
    let live = true;
    const isLive = () => live;
    if (typeof auth === "string") {
      // No Supabase here, but the server may already hold a session for this
      // browser (a `--dev-user` server for local work): let them in if so.
      server.account().then(
        (account) => {
          if (!live) return;
          setPhase(
            account.status === "waitlisted"
              ? { kind: "waitlisted", position: account.position }
              : { kind: "signedIn" },
          );
        },
        () => live && setPhase({ kind: "failed", message: auth }),
      );
      return () => {
        live = false;
      };
    }
    /** Supabase reports one session more than once (initial, signed in): trade each token once. */
    let traded: string | null = null;
    /**
     * Whose session the last token was. A token for someone else with no
     * sign-out between (auth-js can report only "signed in" when an emailed
     * link replaces another person's session) reloads the page, so nothing
     * of the last person's stays in memory or on screen: their tracks, chat,
     * shared reads and waiting outlines. The session is already in storage
     * and the link's code already gone from the address (auth-js saves the
     * one and removes the other before it reports), so the reloaded page
     * signs the new person in as its first, which is no change. The same
     * person's hourly renewal keeps the id and changes nothing.
     */
    let person: string | null = null;
    const stop = auth.watch(
      (token, address, userId) => {
        if (userId !== undefined) {
          if (person !== null && userId !== person) {
            setPhase({ kind: "loading" });
            reload();
            return;
          }
          person = userId;
        }
        accountEmail.current = address;
        if (token === traded) return;
        traded = token;
        signedOutOnPurpose.current = false;
        tradedPerson.current = personOf(token);
        setTabPerson(tradedPerson.current);
        server.start(token).then(
          () => checkAccount(isLive),
          (error: unknown) =>
            live &&
            setPhase({
              kind: "failed",
              message: `The server did not accept the sign-in: ${String(error)}`,
            }),
        );
      },
      () => {
        if (!live) return;
        accountEmail.current = null;
        traded = null;
        person = null;
        setTabPerson(null);
        turnEnded(tabStorage);
        // A sign-out elsewhere (another tab) ends the server's session too.
        server.end().catch(() => {});
        setPhase((p) =>
          p.kind === "sent" || p.kind === "sending" || p.kind === "deleted" ? p : { kind: "signedOut" },
        );
      },
    );
    return () => {
      live = false;
      stop();
    };
  }, [auth, server, checkAccount, reload, tabStorage]);

  /**
   * The server's session ended while Supabase's may not have: a restart ends
   * every server session (#1352). Reload to trade the held one again, at the
   * first moment the reload loses nothing the person is doing, unless there
   * is none, it is someone else's, or the page reloaded for this a moment ago.
   */
  const recoverOrAsk = useCallback(
    async (isLive: () => boolean) => {
      const ask = () => {
        // A message kept for after a reload (#1377) is not this page's to give back now.
        turnEnded(tabStorage);
        setPhase({ kind: "failed", message: "Your session on the server ended. Sign in again." });
      };
      const sameSession = (held: string | null): held is string =>
        held !== null && personOf(held) !== null && personOf(held) === tradedPerson.current;
      // Signed out on purpose: Supabase may still hold its session (its
      // sign-out threw), and trading it again would undo the sign-out.
      if (signedOutOnPurpose.current) return;
      const held = auth && typeof auth !== "string" ? await auth.currentToken().catch(() => null) : null;
      if (!isLive() || signedOutOnPurpose.current) return;
      // Another person signed in since (another tab): not this page's to recover.
      if (!sameSession(held)) {
        ask();
        return;
      }
      stopWaiting.current?.();
      stopWaiting.current = whenQuiet(() => {
        stopWaiting.current = null;
        void (async () => {
          if (!isLive() || signedOutOnPurpose.current) return;
          // Again at the reload: another person may have signed in, in
          // another tab, while this one waited for quiet.
          const still = auth && typeof auth !== "string" ? await auth.currentToken().catch(() => null) : null;
          if (!isLive() || signedOutOnPurpose.current) return;
          if (!sameSession(still)) {
            ask();
            return;
          }
          // Checked and marked at the reload itself, so a wait for quiet
          // cannot stretch the once-a-minute limit.
          if (mayReloadForRestart(tabStorage, now())) reload();
          else ask();
        })();
      });
    },
    [auth, tabStorage, now, reload, whenQuiet],
  );

  useEffect(() => {
    if (!notices) return;
    let live = true;
    const isLive = () => live;
    /** Every call in flight answers 401 at once: act on the first. */
    let recovering = false;
    const stop = notices.subscribe((notice) => {
      if (notice.kind === "signedOut") {
        if (recovering) return;
        recovering = true;
        void recoverOrAsk(isLive);
      } else if (notice.kind === "accountCheck") {
        void checkAccount(isLive);
      } else if (notice.kind === "room") {
        setBanner((shown) => (shown?.kind === "serverFull" ? null : shown));
      } else {
        setBanner(notice);
      }
    });
    return () => {
      live = false;
      stop();
      stopWaiting.current?.();
      stopWaiting.current = null;
    };
  }, [notices, checkAccount, recoverOrAsk]);

  async function startOver() {
    setAccountOpen(false);
    setDeleting(false);
    signedOutOnPurpose.current = true;
    stopWaiting.current?.();
    stopWaiting.current = null;
    setTabPerson(null);
    turnEnded(tabStorage);
    if (auth && typeof auth !== "string") await auth.signOut().catch(() => {});
    // Not only on Supabase's sign-out event: none comes when Supabase cannot
    // be reached, and the server's session would outlive the sign-out.
    server.end().catch(() => {});
    setPhase({ kind: "signedOut" });
  }

  async function deleted() {
    setDeleting(false);
    setAccountOpen(false);
    setTabPerson(null);
    turnEnded(tabStorage);
    setPhase({ kind: "deleted" });
    // The server already ended its session and the Supabase user is gone.
    if (auth && typeof auth !== "string") await auth.signOut().catch(() => {});
  }

  /** Remember the delete, then send a fresh link to the account's address (or sign out to get one). */
  async function freshSignInForDelete(captchaToken?: string): Promise<string> {
    const address = accountEmail.current;
    if (address) {
      const pending = JSON.stringify({ email: address, at: now() });
      safely(() => storage?.setItem(DELETE_AFTER_SIGN_IN, pending), undefined);
    }
    if (!address || !auth || typeof auth === "string") {
      await startOver();
      return "";
    }
    await auth.sendLink(address, link, captchaToken);
    return address;
  }

  if (phase.kind === "signedIn") {
    return (
      <>
        {/* The notice takes its own row above the app, so it never covers the
            app's header (#1355); the app fills what is left. */}
        <div className="flex h-full flex-col" style={{ [ACCOUNT_ROOM]: "6.5rem" } as CSSProperties}>
          {banner && <NoticeBanner
              notice={banner}
              onDismiss={() => {
                notices?.dismissed();
                setBanner(null);
              }}
            />}
          <div className="min-h-0 flex-1">{children}</div>
        </div>
        <AccountMenu
          open={accountOpen}
          onToggle={() => setAccountOpen((o) => !o)}
          onSignOut={() => void startOver()}
          onDelete={() => {
            setAccountOpen(false);
            setDeleting(true);
          }}
        />
        {deleting && (
          <DeleteAccountDialog
            server={server}
            botCheck={botCheck}
            onCancel={() => setDeleting(false)}
            onDeleted={() => void deleted()}
            onFreshSignIn={freshSignInForDelete}
          />
        )}
      </>
    );
  }

  async function send(e: FormEvent) {
    e.preventDefault();
    if (!auth || typeof auth === "string") return;
    if (botCheck && !checkToken) return;
    const address = email.trim();
    const token = checkToken ?? undefined;
    setPhase({ kind: "sending" });
    try {
      await auth.sendLink(address, link, token);
      setPhase({ kind: "sent", email: address });
    } catch (error) {
      setPhase({ kind: "failed", message: `The link could not be sent: ${String(error)}` });
    } finally {
      // Sent or refused, Supabase has spent the token.
      if (botCheck) {
        setCheckToken(null);
        setCheckResets((n) => n + 1);
      }
    }
  }

  const heading =
    phase.kind === "waitlisted"
      ? "You're on the waitlist"
      : phase.kind === "deleted"
        ? "Your account is deleted"
        : "Sign in to edytlab";

  return (
    <main
      data-testid="sign-in"
      className="flex min-h-screen items-center justify-center bg-[var(--bg)] px-4 text-[var(--text)]"
    >
      <div className="w-full max-w-sm rounded-lg border border-[var(--border-strong)] p-6">
        <h1 className="mb-4 text-lg font-semibold">{heading}</h1>
        {phase.kind === "loading" && <p role="status">Checking your sign-in…</p>}
        {(phase.kind === "signedOut" || phase.kind === "sending") && (
          <form onSubmit={send} className="flex flex-col gap-3">
            <label className="flex flex-col gap-1 text-sm">
              Email
              <input
                type="email"
                required
                autoComplete="email"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                className="rounded border border-[var(--border-strong)] bg-transparent px-2 py-1.5"
              />
            </label>
            {botCheck && (
              <BotCheck origin={botCheck} onToken={setCheckToken} resetCount={checkResets} />
            )}
            <button
              type="submit"
              disabled={phase.kind === "sending" || (botCheck !== null && checkToken === null)}
              className="rounded bg-[var(--accent)] px-3 py-1.5 text-sm font-medium disabled:opacity-60"
            >
              {phase.kind === "sending" ? "Sending…" : "Email me a sign-in link"}
            </button>
          </form>
        )}
        {phase.kind === "sent" && (
          <p role="status">
            We sent a sign-in link to {phase.email}. Open it in this browser to continue.
          </p>
        )}
        {phase.kind === "waitlisted" && (
          <div role="status" className="flex flex-col gap-3 text-sm">
            <p>
              edytlab is full for now, so new accounts wait for a place.{" "}
              {phase.position > 0 && (
                <>
                  You are number {phase.position} in line.{" "}
                </>
              )}
              We let people in as places open. Come back later, or check now.
            </p>
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => void checkAccount(() => true)}
                className="rounded bg-[var(--accent)] px-3 py-1.5 font-medium"
              >
                Check again
              </button>
              <button
                type="button"
                onClick={() => void startOver()}
                className="rounded border border-[var(--border-strong)] px-3 py-1.5"
              >
                Sign out
              </button>
            </div>
          </div>
        )}
        {phase.kind === "deleted" && (
          <div role="status" className="flex flex-col gap-3 text-sm">
            <p>Your account, its projects and its files are deleted, and you are signed out.</p>
            <button
              type="button"
              onClick={() => setPhase({ kind: "signedOut" })}
              className="rounded border border-[var(--border-strong)] px-3 py-1.5"
            >
              Back to sign-in
            </button>
          </div>
        )}
        {phase.kind === "failed" && (
          <div role="alert" className="flex flex-col gap-3">
            <p>{phase.message}</p>
            {auth && typeof auth !== "string" && (
              <button
                type="button"
                onClick={() => void startOver()}
                className="rounded border border-[var(--border-strong)] px-3 py-1.5 text-sm"
              >
                Sign in again
              </button>
            )}
          </div>
        )}
      </div>
    </main>
  );
}

/** "1 second", "2 seconds" (#1355). */
function seconds(n: number): string {
  return n === 1 ? "1 second" : `${n} seconds`;
}

/** The words for a page-wide notice, with what the person can do about it. */
function NoticeBanner({ notice, onDismiss }: { notice: BannerNotice; onDismiss: () => void }) {
  let message: string;
  let action: { label: string; onClick: () => void } | undefined;
  let tone: "error" | "warning" = "warning";
  switch (notice.kind) {
    case "rate":
      message =
        notice.retryAfterSeconds !== null && notice.retryAfterSeconds > 0
          ? `Too many requests at once. Wait ${seconds(notice.retryAfterSeconds)}, then try again.`
          : "Too many requests at once. Wait a moment, then try again.";
      break;
    case "dailyLimit": {
      const at = notice.resetsAt ? localTime(notice.resetsAt) : null;
      message = at ? `${notice.message}. That is ${at} your time.` : notice.message;
      break;
    }
    case "serverFull":
      message =
        notice.retryAfterSeconds !== null && notice.retryAfterSeconds > 0
          ? `The server is full right now: every place is in use. Reload in ${seconds(notice.retryAfterSeconds)} to try again.`
          : "The server is full right now: every place is in use. Reload in a minute to try again.";
      action = { label: "Reload", onClick: () => window.location.reload() };
      break;
    case "storageFull":
      tone = "error";
      message = notice.message;
      break;
    case "reload":
      message = notice.message;
      action = { label: "Reload", onClick: () => window.location.reload() };
      break;
  }
  return (
    <div className="shrink-0" data-testid="server-notice">
      <ErrorBanner
        message={message}
        tone={tone}
        action={action}
        onDismiss={onDismiss}
        dismissLabel="Dismiss notice"
      />
    </div>
  );
}

/**
 * The CSS custom property through which the signed-in page asks the app's
 * status bar to leave room at its right end for the Account button. The
 * desktop has no gate, so the bar there keeps its own padding.
 */
export const ACCOUNT_ROOM = "--account-room";

function AccountMenu({
  open,
  onToggle,
  onSignOut,
  onDelete,
}: {
  open: boolean;
  onToggle: () => void;
  onSignOut: () => void;
  onDelete: () => void;
}) {
  return (
    // Sits at the right end of the app's status bar, which leaves it room
    // (`ACCOUNT_ROOM`) rather than having it cover the version (#1365).
    <div className="fixed bottom-[3px] right-2 z-40 flex flex-col items-end gap-1 text-sm">
      {open && (
        <div
          role="menu"
          aria-label="Account"
          className="flex flex-col rounded-md border border-[var(--border-strong)] bg-[var(--surface-elev-2)] py-1"
        >
          <button type="button" role="menuitem" onClick={onSignOut} className="px-3 py-1.5 text-left hover:bg-white/5">
            Sign out
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={onDelete}
            className="px-3 py-1.5 text-left text-[var(--danger)] hover:bg-white/5"
          >
            Delete account…
          </button>
        </div>
      )}
      <button
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={onToggle}
        className="rounded-md border border-[var(--border-strong)] bg-[var(--surface-elev-2)] px-2.5 py-0.5 text-xs"
      >
        Account
      </button>
    </div>
  );
}

type DeleteStep =
  | { kind: "confirm" }
  /** The server wants a fresh sign-in, and the link waits for the bot check. */
  | { kind: "check" }
  | { kind: "working" }
  | { kind: "linkSent"; email: string }
  | { kind: "failed"; message: string };

/** The word typed to confirm, so a stray click cannot delete an account. */
const CONFIRM_WORD = "delete";

function DeleteAccountDialog({
  server,
  botCheck,
  onCancel,
  onDeleted,
  onFreshSignIn,
}: {
  server: ServerSession;
  /** The bot check's origin, or `null` when links need no token. */
  botCheck: string | null;
  onCancel: () => void;
  onDeleted: () => void;
  /** Sends a fresh link (with the bot check's token) and resolves with its address ("" when it signed out instead). */
  onFreshSignIn: (captchaToken?: string) => Promise<string>;
}) {
  const [typed, setTyped] = useState("");
  const [step, setStep] = useState<DeleteStep>({ kind: "confirm" });
  const [checkToken, setCheckToken] = useState<string | null>(null);
  const [checkResets, setCheckResets] = useState(0);

  async function sendFreshLink(captchaToken?: string) {
    setStep({ kind: "working" });
    try {
      const address = await onFreshSignIn(captchaToken);
      if (address) setStep({ kind: "linkSent", email: address });
    } catch (error) {
      setStep({ kind: "failed", message: String(error) });
    } finally {
      if (captchaToken !== undefined) {
        setCheckToken(null);
        setCheckResets((n) => n + 1);
      }
    }
  }

  async function remove() {
    setStep({ kind: "working" });
    try {
      const answer = await server.deleteAccount();
      if (answer.kind === "deleted") {
        onDeleted();
        return;
      }
    } catch (error) {
      setStep({ kind: "failed", message: String(error) });
      return;
    }
    if (botCheck) {
      setStep({ kind: "check" });
      return;
    }
    await sendFreshLink();
  }

  const ready = typed.trim().toLowerCase() === CONFIRM_WORD && step.kind !== "working";
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 px-4">
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="delete-account-title"
        className="w-full max-w-sm rounded-lg border border-[var(--border-strong)] bg-[var(--bg)] p-6 text-sm text-[var(--text)]"
      >
        <h2 id="delete-account-title" className="mb-3 text-base font-semibold">
          Delete your account
        </h2>
        {step.kind === "check" && botCheck ? (
          <div className="mb-3 flex flex-col gap-3">
            <p>
              For safety, deleting needs a sign-in from the last 10 minutes. Pass the bot check to
              get a fresh sign-in link.
            </p>
            <BotCheck origin={botCheck} onToken={setCheckToken} resetCount={checkResets} />
          </div>
        ) : step.kind === "linkSent" ? (
          <p role="status">
            For safety, deleting needs a sign-in from the last 10 minutes. We sent a new sign-in link
            to {step.email}. Open it in this browser, and this box opens again so you can finish.
          </p>
        ) : (
          <>
            <p className="mb-3">
              This deletes your account and every project and file it has on the server, then signs
              you out. It cannot be undone.
            </p>
            <label className="mb-3 flex flex-col gap-1">
              Type {CONFIRM_WORD} to confirm
              <input
                value={typed}
                onChange={(e) => setTyped(e.target.value)}
                autoComplete="off"
                className="rounded border border-[var(--border-strong)] bg-transparent px-2 py-1.5"
              />
            </label>
            {step.kind === "failed" && (
              <p role="alert" className="mb-3 text-[var(--danger)]">
                {step.message}
              </p>
            )}
          </>
        )}
        <div className="flex justify-end gap-2">
          <button
            type="button"
            onClick={onCancel}
            className="rounded border border-[var(--border-strong)] px-3 py-1.5"
          >
            {step.kind === "linkSent" ? "Close" : "Cancel"}
          </button>
          {step.kind === "check" && (
            <button
              type="button"
              disabled={checkToken === null}
              onClick={() => void sendFreshLink(checkToken ?? undefined)}
              className="rounded bg-[var(--accent)] px-3 py-1.5 font-medium disabled:opacity-60"
            >
              Email me a fresh link
            </button>
          )}
          {step.kind !== "linkSent" && step.kind !== "check" && (
            <button
              type="button"
              disabled={!ready}
              onClick={() => void remove()}
              className="rounded bg-[var(--danger)] px-3 py-1.5 font-medium text-white disabled:opacity-60"
            >
              {step.kind === "working" ? "Deleting…" : "Delete my account"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/** The gate as the browser build mounts it: Supabase from the build's settings, the real server. */
export function BrowserSignIn({ children }: { children: ReactNode }) {
  const [auth, setAuth] = useState<SupabaseAuth | string | null>(null);
  const [check] = useState<BotCheckSetting>(() => botCheckSetting(window.location.origin));
  useEffect(() => {
    if (check.kind === "wrong") {
      setAuth(check.reason);
      return;
    }
    const config = supabaseConfig();
    if ("missing" in config) {
      setAuth(`This build has no sign-in configured (${config.missing.join(", ")}).`);
      return;
    }
    loadSupabaseAuth(config).then(setAuth, (error: unknown) =>
      setAuth(`Sign-in could not load: ${String(error)}`),
    );
  }, [check]);
  return (
    <SignInGate
      auth={auth}
      server={serverSession}
      notices={serverNotices}
      botCheck={check.kind === "on" ? check.origin : null}
    >
      {children}
    </SignInGate>
  );
}
