/**
 * Sign-in for the browser build (ADR 0013 §2, §9 row 10).
 *
 * The person signs in with Supabase Auth by an emailed link. Supabase's own
 * client (`@supabase/auth-js`) keeps the session in the page and refreshes
 * its access token; each token it hands out, the first and every refresh,
 * is traded for the server's HttpOnly session cookie (`serverSession` in
 * `lib/transport/http`), which is what every other request carries. The
 * server verifies the token itself and never sees a password.
 *
 * The client is loaded with a dynamic `import()` only when the build is the
 * browser's, so the desktop bundle's main chunk does not carry it and the
 * desktop never contacts Supabase.
 *
 * Configuration is read when the browser build is made:
 * `VITE_SUPABASE_URL` (the project, such as `https://abcd.supabase.co`) and
 * `VITE_SUPABASE_PUBLISHABLE_KEY` (public by design; Supabase's row-level
 * security, not this key, guards data, and this app keeps none there).
 */

/** What the sign-in page needs from Supabase. */
export interface SupabaseAuth {
  /**
   * Calls `onToken` with the access token whenever there is a session (at
   * once if there is one already, and on every refresh), the account's
   * email address and its user id, and `onSignedOut` when there is none.
   * Returns a function that stops watching.
   */
  watch(
    onToken: (accessToken: string, email: string | null, userId?: string) => void,
    onSignedOut: () => void,
  ): () => void;
  /**
   * Emails a sign-in link that comes back to `redirectTo`. Sign-up is open:
   * a new address gets an account. `captchaToken` is passed to Supabase when
   * the project turns CAPTCHA on. Rejects with a message the page can show.
   */
  sendLink(email: string, redirectTo: string, captchaToken?: string): Promise<void>;
  /** Ends the Supabase session: everywhere, or in this browser at least when Supabase is out of reach. */
  signOut(): Promise<void>;
  /**
   * The access token of the session this browser holds, or `null` when it
   * holds none (#1352: a server restart ends the server's session, not this one).
   */
  currentToken(): Promise<string | null>;
}

export interface SupabaseConfig {
  url: string;
  publishableKey: string;
}

/** The build's Supabase settings, or `null` with what is missing. */
export function supabaseConfig(
  env: { VITE_SUPABASE_URL?: string; VITE_SUPABASE_PUBLISHABLE_KEY?: string } = import.meta.env,
): SupabaseConfig | { missing: string[] } {
  const url = env.VITE_SUPABASE_URL?.trim().replace(/\/+$/, "") ?? "";
  const publishableKey = env.VITE_SUPABASE_PUBLISHABLE_KEY?.trim() ?? "";
  const missing = [
    ...(url ? [] : ["VITE_SUPABASE_URL"]),
    ...(publishableKey ? [] : ["VITE_SUPABASE_PUBLISHABLE_KEY"]),
  ];
  return missing.length > 0 ? { missing } : { url, publishableKey };
}

/** A `SupabaseAuth` for `config`, over Supabase's own client. */
export async function loadSupabaseAuth(config: SupabaseConfig): Promise<SupabaseAuth> {
  const { AuthClient } = await import("@supabase/auth-js");
  const client = new AuthClient({
    url: `${config.url}/auth/v1`,
    headers: { apikey: config.publishableKey },
    storageKey: "edytlab-auth",
    persistSession: true,
    autoRefreshToken: true,
    // The emailed link comes back with a code in the URL (PKCE), which the
    // client exchanges for a session and removes from the address bar.
    detectSessionInUrl: true,
    flowType: "pkce",
  });
  return {
    watch(onToken, onSignedOut) {
      const { data } = client.onAuthStateChange((_event, session) => {
        // Supabase asks that the callback not await: hand off to a task.
        setTimeout(
          () =>
            session
              ? onToken(session.access_token, session.user.email ?? null, session.user.id)
              : onSignedOut(),
          0,
        );
      });
      return () => data.subscription.unsubscribe();
    },
    async sendLink(email, redirectTo, captchaToken) {
      const { error } = await client.signInWithOtp({
        email,
        // Open sign-up (owner's choice, 2026-12-21): a new address is a new account.
        options: { emailRedirectTo: redirectTo, shouldCreateUser: true, captchaToken },
      });
      if (error) throw linkError(error);
    },
    async signOut() {
      // Everywhere first. When Supabase cannot be reached that fails, keeps
      // this browser's session and fires no sign-out, so the next load would
      // sign back in: then end it here at least ("local" removes the session
      // before its own request, and fires the sign-out).
      const { error } = await client.signOut();
      if (error) await client.signOut({ scope: "local" });
    },
    async currentToken() {
      const { data } = await client.getSession();
      return data.session?.access_token ?? null;
    },
  };
}

/** The page's words for a failed link request; Supabase's own message otherwise. */
export function linkError(error: { status?: number; code?: string; message: string }): string {
  if (error.status === 429 || error.code?.startsWith("over_") === true) {
    return "Too many sign-in emails were asked for. Wait a few minutes, then try again.";
  }
  if (error.code === "captcha_failed") {
    return "The check that you are not a bot failed. Reload the page and try again.";
  }
  return error.message;
}
