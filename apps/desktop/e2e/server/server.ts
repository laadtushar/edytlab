/**
 * The servers the server suite starts (ADR 0013 §9 rows 7 and 10), and who
 * they sign in.
 *
 * Dev mode (`--dev-user`), for the wire checks in `conformance.spec.ts`:
 * `FIXTURE` serves one project with one node, `EMPTY` a project with no
 * history yet. Only the API is driven there: the browser build signs in
 * through Supabase, so its page cannot use a dev-mode server.
 *
 * Hosted mode (`--supabase-url`), for everything the page does: each `Site`
 * is one `edytlab-server` signing in through the Supabase stand-in
 * (`supabase-standin.mjs`), and one `vite preview` of the same build that
 * proxies the server's routes, so page and API share an origin as in
 * production. The sites differ only in the server setting a spec needs.
 */
export const DEV_USER = "e2e";
export const FIXTURE = { port: 5288, url: "http://127.0.0.1:5288" };
export const EMPTY = { port: 5289, url: "http://127.0.0.1:5289" };
/** Where `playwright.server.config.ts` puts the fixture's head id for the specs. */
export const HEAD_ENV = "EDYTLAB_E2E_FIXTURE_HEAD";
/** Where the config puts the temporary root that holds every server's data. */
export const ROOT_ENV = "EDYTLAB_E2E_ROOT";

/** The Supabase stand-in, and the keys the build and the server are given. */
export const STANDIN = { port: 5390, url: "http://127.0.0.1:5390" };
export const PUBLISHABLE_KEY = "sb_publishable_e2e_standin";
export const SECRET_KEY = "sb_secret_e2e_standin";

export interface Site {
  /** Names the site's data folder under the root. */
  name: string;
  /** `edytlab-server`'s port. */
  server: number;
  /** The page's port; its origin is the server's `--origin`. */
  page: number;
  /** Flags this site adds to the server's command line. */
  flags: string;
}

const site = (name: string, server: number, page: number, flags = ""): Site => ({ name, server, page, flags });

/** Sign-in and the account: the default `baseURL`. */
export const MAIN = site("main", 5290, 5299);
/**
 * The editor (history, labels) and projects (picker, upload), on servers of
 * their own. A workaround: the server lets one address trade 20 sign-ins a
 * minute, and the gate trades each sign-in about three times, so one server
 * cannot take the whole suite's sign-ins from 127.0.0.1 in a minute.
 */
export const EDITOR = site("editor", 5280, 5281);
export const PROJECTS = site("projects", 5282, 5283);
/** One account fits, so the second person to sign in waits. */
export const WAITLIST = site("waitlist", 5291, 5298, "--max-accounts 1");
/** The data volume counts as full at 1%, so no new account is made. */
export const FULL_DISK = site("full-disk", 5292, 5297, "--disk-high-water 1");
/** A storage quota of one byte: the first project fills it, so writes after it are refused (507). */
export const QUOTA = site("quota", 5294, 5295, "--quota-bytes 1");
/** A small burst and a slow refill, so a page soon meets the rate limit (429). */
export const RATE = site("rate", 5293, 5296, "--rate-burst 4 --rate-per-minute 1");

/** One minute of render time a day (#1376); its specs use the day up beforehand. */
export const RENDER_LIMIT = site("render-limit", 5284, 5285, "--render-minutes-per-day 1");

/** Several live workspaces in one process (#1186), so two people are in at once. */
export const SHARED = site("shared", 5286, 5287, "--max-workspaces 4");

/**
 * The page served by edytlab-server itself (`--web-root`), as deployed, so
 * its Content-Security-Policy applies; every other site's page comes from
 * `vite preview`, which sends none.
 */
export const SELF_SERVED = site("self-served", 5279, 5279);

/** A one-minute track ceiling (#1188's result-size check), so an edit soon passes it. */
export const TRACK_LIMIT = site("track-limit", 5277, 5278, "--max-track-minutes 1");
/** 8 MiB of decoded audio at once (#1188's memory budget): a minute-long upload does not fit. */
export const AUDIO_BUDGET = site("audio-budget", 5275, 5276, "--audio-memory-mib 8");

/**
 * A chat turn on the real server: every agent talks to the stand-in model
 * (`--stand-in-model`, a test build's flag), which calls the tool a message
 * names (`/tool <name> <json>`) or waits (`/sleep <ms>`).
 */
export const CHAT = site("chat", 5271, 5272, "--stand-in-model");
/** The same, with 8 MiB for decoded audio, so a tool's decode can find the budget full. */
export const CHAT_BUDGET = site("chat-budget", 5273, 5274, "--stand-in-model --audio-memory-mib 8");
/** The same, with 2 MB of storage: a short upload fits and a tool's long write does not. */
export const CHAT_QUOTA = site("chat-quota", 5269, 5270, "--stand-in-model --quota-bytes 2000000");

export const SITES = [
  MAIN, EDITOR, PROJECTS, WAITLIST, FULL_DISK, RATE, QUOTA, RENDER_LIMIT, SHARED, SELF_SERVED, TRACK_LIMIT, AUDIO_BUDGET,
  CHAT, CHAT_BUDGET, CHAT_QUOTA,
];

export const pageUrl = (s: Site) => `http://127.0.0.1:${s.page}`;
export const serverUrl = (s: Site) => `http://127.0.0.1:${s.server}`;
