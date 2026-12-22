/// <reference types="vite/client" />

/** The app's version from `tauri.conf.json`, set by `vite.config.ts`. */
declare const __APP_VERSION__: string;

interface ImportMetaEnv {
  /** `http` for the browser build (ADR 0013); unset for the desktop. See `lib/transport`. */
  readonly VITE_EDYTLAB_TRANSPORT?: string;
}
