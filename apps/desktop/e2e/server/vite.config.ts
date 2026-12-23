/**
 * The real app built for the browser (`VITE_EDYTLAB_TRANSPORT=http`), signing
 * in through the Supabase stand-in, served by `vite preview` with the server's
 * routes proxied to one `edytlab-server`, so the page and the API share one
 * origin as they will in production (ADR 0013 §2: cookies on the same origin,
 * CORS closed). `E2E_SERVER_URL` names the server a preview proxies to; one
 * build serves every site in `server.ts`.
 */

import { defineConfig, mergeConfig, type UserConfig } from "vite";

import appConfig from "../../vite.config";
import { MAIN, PUBLISHABLE_KEY, STANDIN, serverUrl } from "./server";

export default defineConfig(async (env) => {
  const base: UserConfig =
    typeof appConfig === "function" ? await appConfig(env) : await appConfig;
  // Read from the environment, not `define`d: `supabaseConfig` takes
  // `import.meta.env` whole, which a `define` of one key does not reach.
  if (!process.env.E2E_NO_SUPABASE) {
    process.env.VITE_SUPABASE_URL = STANDIN.url;
    process.env.VITE_SUPABASE_PUBLISHABLE_KEY = PUBLISHABLE_KEY;
  }
  const target = process.env.E2E_SERVER_URL ?? serverUrl(MAIN);
  const proxy = {
    "/api": { target, changeOrigin: false },
    "/auth": { target, changeOrigin: false },
    "/healthz": { target, changeOrigin: false },
  };
  return mergeConfig(base, {
    define: {
      "import.meta.env.VITE_EDYTLAB_TRANSPORT": JSON.stringify("http"),
    },
    build: { outDir: process.env.E2E_OUT_DIR ?? "e2e/server/.dist", emptyOutDir: true },
    preview: { proxy },
  });
});
