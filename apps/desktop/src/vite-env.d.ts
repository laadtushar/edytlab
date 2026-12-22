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
}
