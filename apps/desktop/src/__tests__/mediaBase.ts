/**
 * The media server base the tests' stand-in `media_server_url` answers with.
 * A file's URL is `mediaFileUrl(path)`, as `mediaServerUrl` in
 * `lib/transport/tauri.ts` builds it.
 */
export const MEDIA_BASE = "http://127.0.0.1:1/media";

export function mediaFileUrl(path: string): string {
  return `${MEDIA_BASE}/file?p=${encodeURIComponent(path)}`;
}
