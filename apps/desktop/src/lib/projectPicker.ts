/**
 * Pick the project to open, start or Save As into (#156, ADR 0013 §2).
 *
 * A project is a folder: the store lives in `.audiograph/` inside it. On
 * the desktop this is the OS folder picker and returns the folder's
 * absolute path. In the browser there is no folder to pick; the server
 * names projects by id, and the picker will be an in-page list of the
 * person's projects (`list_recent_projects`) with a field for a new one
 * (`create_project`, a server command not built yet). Either way the
 * result is what `open_project` and `save_project_as` take, or `null` when
 * the person cancels.
 */

import { transport, transportKind } from "./transport";

/** The project the person picked, as `open_project` takes it, or `null` when cancelled. */
export async function pickProjectDirectory(): Promise<string | null> {
  if (transportKind === "http") {
    throw new Error("Opening a project in the browser needs the hosted server (ADR 0013 §9), which is not built yet.");
  }
  const result = await transport.openDialog({ multiple: false, directory: true });
  return typeof result === "string" ? result : null;
}
