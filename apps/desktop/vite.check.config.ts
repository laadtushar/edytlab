/**
 * Builds the bot-check page (`check/index.html`, `src/checkPage`) on its own
 * into `dist-check/`, for the check origin (see `src/lib/botCheck.ts`). It shares
 * nothing with the app's build and must never be copied into the app's
 * `--web-root`: Turnstile is allowed only on the check origin.
 *
 *   VITE_TURNSTILE_SITE_KEY=… VITE_APP_ORIGIN=https://app.example \
 *     pnpm --filter @edytlab/desktop build:check
 */

import { fileURLToPath } from "node:url";

import { defineConfig, loadEnv } from "vite";

const here = (path: string) => fileURLToPath(new URL(path, import.meta.url));

export default defineConfig(({ mode }) => {
  const env = { ...loadEnv(mode, here("."), "VITE_"), ...process.env };
  for (const name of ["VITE_TURNSTILE_SITE_KEY", "VITE_APP_ORIGIN"]) {
    if (!env[name]) throw new Error(`build:check needs ${name}`);
  }
  // The same rule as the app's VITE_BOT_CHECK_ORIGIN (src/lib/botCheck.ts):
  // https, or plain http on this machine for local tests.
  const origin =
    /^(https:\/\/[A-Za-z0-9.-]+|http:\/\/(localhost|127\.0\.0\.1))(:\d+)?$/;
  if (!origin.test(env.VITE_APP_ORIGIN ?? "")) {
    throw new Error(
      "VITE_APP_ORIGIN must be an https origin (https://host[:port], nothing else)",
    );
  }
  return {
    // Its own root, so the page builds as `index.html` and is served at `/`.
    root: here("./check"),
    envDir: here("."),
    publicDir: false,
    build: {
      outDir: here("./dist-check"),
      emptyOutDir: true,
      sourcemap: false,
    },
  };
});
