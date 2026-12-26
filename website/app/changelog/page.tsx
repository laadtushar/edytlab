import type { Metadata } from "next";
import { Fragment } from "react";

import { LegalShell } from "@/components/landing/legal-shell";
import { pageSocial } from "@/lib/seo";

const title = "Changelog: release notes";
const description =
  "What changed in the latest edytlab releases, newest first. Every release and its installers are on GitHub Releases.";

export const metadata: Metadata = {
  title,
  description,
  alternates: { canonical: "/changelog" },
  ...pageSocial("/changelog", `${title} · edytlab`, description),
};

type Bullet = string | { text: string; href: string };

interface Entry {
  version: string;
  date: string;
  summary: string;
  bullets: Bullet[];
}

// Static, updated by hand as releases land: the newest three, at most three
// one-line bullets each. Older releases are on GitHub Releases, not here.
const entries: Entry[] = [
  {
    version: "v0.11.0",
    date: "2026-12",
    summary: "Get back a recording a crash cut off, and play and draw long projects without running out of memory.",
    bullets: [
      "New: if edytlab or your computer stops while you record, reopening the project offers the take back, to add to the project or discard. Takes stream to disk as you record and are saved inside the open project, never the app's working folder.",
      "Faster: long mixes play and seek without loading into memory, long multitrack projects draw, History refreshes faster on big projects, WAV files read about 35 times faster and Opus files import in about a second.",
      "Fixed: a recent project on an unplugged drive stays in Recent, marked as not found; installing a plugin no longer freezes the window; snapped cuts land on zero crossings; a click on the timeline while the mix loads is kept; track, bus and project names are capped at 120 characters, and label and marker names at one line of 200; with reduce motion on, a dialog reopened right after closing no longer vanishes; an MCP server command typed with spaces around it now starts. An edit whose result would run past 24 hours is refused before it starts. On Linux the .deb and AppImage now need glibc 2.39 (Ubuntu 24.04, Debian 13 or newer).",
    ],
  },
  {
    version: "v0.10.1",
    date: "2026-12",
    summary: "Open Apple Lossless files on Linux, and Play always plays the mix you just made.",
    bullets: [
      "Fixed: on Linux the file picker and the start screen now offer M4A, so Apple Lossless (ALAC) files open there. An AAC M4A on Linux, which has no system decoder, is refused with a message that names AAC and says what to convert it to.",
      "Fixed: pressing Play right after Preview waits for the new mix to load instead of playing the mix from before the edit. When the player fails to load a mix, edytlab tries again and then says so, instead of leaving Play disabled.",
    ],
  },
  {
    version: "v0.10.0",
    date: "2026-12",
    summary: "Edit a project from another AI app with edytlab-mcp, and import ALAC.",
    bullets: [
      "New: edytlab-mcp serves edytlab's tools to Claude Desktop, Claude Code or any other MCP client, for one project at a time: read mode only looks, edit mode changes the project, and full mode also exports. It ships in every installer and as a standalone archive, reports progress and can be cancelled, and offers your skills as prompts. While it edits a project, an edytlab window cannot open the same project, and the other way round.",
      "New: Apple Lossless (ALAC) M4A files import on every platform, Linux included.",
      "Fixed: when the model refuses a step, edytlab now says so instead of showing an empty reply, and runs none of that step's tool calls. M4A files with a long edit list decode correctly on Windows, and stem separation gives back its memory on macOS. The track and capabilities menus ease in.",
    ],
  },
];

function Bullets({ items }: { items: Bullet[] }) {
  return (
    <ul>
      {items.map((b, i) => (
        <li key={i}>
          {typeof b === "string" ? (
            b
          ) : (
            <>
              {b.text} <a href={b.href}>Details</a>
            </>
          )}
        </li>
      ))}
    </ul>
  );
}

export default function ChangelogPage() {
  return (
    <LegalShell title="Changelog" path="/changelog">
      <p>
        Newest first. Every earlier release, with installers and tags, is on{" "}
        <a href="https://github.com/laadtushar/edytlab/releases">
          GitHub Releases
        </a>
        .
      </p>
      {/* Flat — heading, summary, list — so the shell's cascade reveals
          each part as it arrives instead of a whole release at once. */}
      {entries.map((e) => (
        <Fragment key={e.version}>
          <h2>
            {e.version}
            <span className="ml-3 text-sm font-normal text-muted-foreground">
              {e.date}
            </span>
          </h2>
          <p>{e.summary}</p>
          <Bullets items={e.bullets} />
        </Fragment>
      ))}
    </LegalShell>
  );
}
