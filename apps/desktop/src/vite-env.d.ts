/// <reference types="vite/client" />

/** The app's version from `tauri.conf.json`, set by `vite.config.ts`. */
declare const __APP_VERSION__: string;

interface ImportMetaEnv {
  /** `http` for the browser build (ADR 0013); unset for the desktop. See `lib/transport`. */
  readonly VITE_EDYTLAB_TRANSPORT?: string;
  /** The browser build's Supabase project, such as `https://abcd.supabase.co`. See `lib/signIn`. */
  readonly VITE_SUPABASE_URL?: string;
  /** That project's publishable key, which is public by design. See `lib/signIn`. */
  readonly VITE_SUPABASE_PUBLISHABLE_KEY?: string;
  /** The bot-check page's origin; unset turns the check off. See `lib/botCheck`. */
  readonly VITE_BOT_CHECK_ORIGIN?: string;
  /** The Turnstile widget's site key, for the bot-check page only. See `checkPage`. */
  readonly VITE_TURNSTILE_SITE_KEY?: string;
  /** The app's origin, the only one the bot-check page posts to. See `checkPage`. */
  readonly VITE_APP_ORIGIN?: string;
}
