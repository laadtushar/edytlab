/**
 * Pick the project to open, start or Save As into (#156, ADR 0013 §2).
 *
 * A project is a folder: the store lives in `.audiograph/` inside it. On
 * the desktop this is the OS folder picker and returns the folder's
 * absolute path, whatever the purpose. In the browser there is no folder to
 * pick: the server names projects by id (#1187), and the picker is the
 * in-page `WebProjectPicker`, which lists the person's projects
 * (`list_recent_projects`) and makes new ones (`create_project`). Either
 * way the result is what `open_project` and `save_project_as` take, or
 * `null` when the person cancels.
 */

import { transport, transportKind } from "./transport";

/**
 * What the pick is for. The browser asks differently for each: Open lists
 * the person's projects, New and Save As ask only for a name, because Save
 * As copies into a new, empty project.
 */
export type ProjectPickPurpose = "open" | "new" | "saveAs";

type WebPicker = (purpose: ProjectPickPurpose) => Promise<string | null>;

let webPicker: WebPicker | null = null;

/**
 * Called by the mounted `WebProjectPicker`; returns the function that
 * unregisters it.
 */
export function registerWebProjectPicker(picker: WebPicker): () => void {
  webPicker = picker;
  return () => {
    if (webPicker === picker) webPicker = null;
  };
}

/** The project the person picked, as `open_project` takes it, or `null` when cancelled. */
export async function pickProjectDirectory(
  purpose: ProjectPickPurpose = "open",
): Promise<string | null> {
  if (transportKind === "http") {
    if (!webPicker) throw new Error("The project picker is not ready yet; try again in a moment.");
    return webPicker(purpose);
  }
  const result = await transport.openDialog({ multiple: false, directory: true });
  return typeof result === "string" ? result : null;
}
