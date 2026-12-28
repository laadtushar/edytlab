/**
 * The URL prefix `convertFileSrc` points at, shared by the page and the
 * server that answers it.
 *
 * A module of its own, with no imports, because both sides need it and
 * they cannot share anything heavier: the page is bundled for the
 * browser, and `vite.config.ts` imports Node's `fs`.
 */
export const FILE_ROUTE = "/__e2e_file__/";

/**
 * The base URL `media_server_url` answers with in the harness: the stand-in
 * for the desktop's loopback media server (#1220). The page streams the mix
 * from `${MEDIA_ROUTE}/file?p=<encoded path>`, which the same fixture server
 * answers, on the page's own origin.
 */
export const MEDIA_ROUTE = "/__e2e_media__";
