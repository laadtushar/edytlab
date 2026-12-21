/**
 * SignInGate — the browser build's sign-in page (ADR 0013 §9 row 10).
 *
 * Nothing behind it renders until the server holds a session: every
 * command needs one, and the app would only show a wall of 401s. While
 * Supabase has a session, each access token it hands out is traded for the
 * server's (see `lib/signIn`); when the trade fails the page says why and
 * offers to sign in again. With no session, one email field sends a sign-in
 * link that comes back to this page.
 *
 * The desktop build never mounts this (`main.tsx`).
 */

import { useEffect, useState, type FormEvent, type ReactNode } from "react";

import { loadSupabaseAuth, supabaseConfig, type SupabaseAuth } from "../lib/signIn";
import { serverSession, type ServerSession } from "../lib/transport/http";

type Phase =
  | { kind: "loading" }
  | { kind: "signedOut" }
  | { kind: "sending" }
  | { kind: "sent"; email: string }
  | { kind: "signedIn" }
  | { kind: "failed"; message: string };

interface SignInGateProps {
  /** Supabase, once loaded; `null` while it loads. A string is why it cannot be. */
  auth: SupabaseAuth | string | null;
  server: ServerSession;
  /** Where the emailed link returns; the page's own address by default. */
  redirectTo?: string;
  children: ReactNode;
}

export function SignInGate({ auth, server, redirectTo, children }: SignInGateProps) {
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [email, setEmail] = useState("");

  useEffect(() => {
    if (auth === null) return;
    if (typeof auth === "string") {
      setPhase({ kind: "failed", message: auth });
      return;
    }
    let live = true;
    const stop = auth.watch(
      (token) => {
        server.start(token).then(
          () => live && setPhase({ kind: "signedIn" }),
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
        // A sign-out elsewhere (another tab) ends the server's session too.
        server.end().catch(() => {});
        setPhase((p) => (p.kind === "sent" || p.kind === "sending" ? p : { kind: "signedOut" }));
      },
    );
    return () => {
      live = false;
      stop();
    };
  }, [auth, server]);

  if (phase.kind === "signedIn") return <>{children}</>;

  async function send(e: FormEvent) {
    e.preventDefault();
    if (!auth || typeof auth === "string") return;
    const address = email.trim();
    setPhase({ kind: "sending" });
    try {
      await auth.sendLink(address, redirectTo ?? window.location.origin + window.location.pathname);
      setPhase({ kind: "sent", email: address });
    } catch (error) {
      setPhase({ kind: "failed", message: `The link could not be sent: ${String(error)}` });
    }
  }

  async function startOver() {
    if (auth && typeof auth !== "string") await auth.signOut().catch(() => {});
    setPhase({ kind: "signedOut" });
  }

  return (
    <main
      data-testid="sign-in"
      className="flex min-h-screen items-center justify-center bg-[var(--bg)] px-4 text-[var(--text)]"
    >
      <div className="w-full max-w-sm rounded-lg border border-[var(--border-strong)] p-6">
        <h1 className="mb-4 text-lg font-semibold">Sign in to edytlab</h1>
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
            <button
              type="submit"
              disabled={phase.kind === "sending"}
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

/** The gate as the browser build mounts it: Supabase from the build's settings, the real server. */
export function BrowserSignIn({ children }: { children: ReactNode }) {
  const [auth, setAuth] = useState<SupabaseAuth | string | null>(null);
  useEffect(() => {
    const config = supabaseConfig();
    if ("missing" in config) {
      setAuth(`This build has no sign-in configured (${config.missing.join(", ")}).`);
      return;
    }
    loadSupabaseAuth(config).then(setAuth, (error: unknown) =>
      setAuth(`Sign-in could not load: ${String(error)}`),
    );
  }, []);
  return (
    <SignInGate auth={auth} server={serverSession}>
      {children}
    </SignInGate>
  );
}
