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
    version: "v0.13.1",
    date: "2027-01",
    summary: "Fixes: a project can no longer be left with history that can't be read, plus fixes for timed takes, Settings, MCP servers and recipes.",
    bullets: [
      "Fixed: a value that isn't a real number (such as \"inf\" in an imported label file) is refused instead of leaving the project's history unreadable.",
      "Fixed: Stop during a timed take cancels the timer; a new skill or MCP server no longer replaces one with the same name; one bad profile file or an unreadable mcp.json no longer loses your settings.",
      "Fixed: an MCP server can't read a model provider's key slot, a recipe can only make edits and load files, and a reply stream that starts with a byte order mark no longer breaks the chat.",
    ],
  },
  {
    version: "v0.13.0",
    date: "2026-12",
    summary: "Claude Sonnet 5.6 is the new default model, with progress notes during longer edits and fixes for chat replies and Settings.",
    bullets: [
      "New: the default Claude model is Claude Sonnet 5.6, and Claude Opus 5.6 is in the model list. A model you saved in Settings is kept. On Anthropic's own API, Claude shows short progress notes between the steps of a longer edit.",
      "Fixed: a note Claude writes before running a tool now ends its own paragraph instead of running into the reply; a gateway or proxy set as Anthropic's address is no longer asked for progress notes; saving a key in Settings after switching to a provider that had none no longer brings back the Welcome screen.",
      "Faster: within one request, Anthropic caches the conversation so far as well as the instructions and tools, so later steps of a multi-step edit send less new text.",
    ],
  },
  {
    version: "v0.12.0",
    date: "2026-12",
    summary: "Built on Tauri 2.13, with audio read only through edytlab's own media server, and fixes for 24-bit WAV, exports and MCP servers.",
    bullets: [
      "New: Settings > Skills lists a skill file you edited by hand that edytlab couldn't read, with the reason and a Delete button, instead of hiding it.",
      "Fixed: 24-bit WAV files stored in 4-byte samples no longer play as noise; a failed export no longer leaves a broken file or destroys the one it was replacing; opening a project from Recent no longer carries the last project's view; an MCP server command pasted with quote marks now starts, and a result from an MCP server can no longer open a player; Measure waits for the audio devices to settle before its sweeps.",
      "Changed: built on Tauri 2.13 (newer GTK and GLib on Linux). The window reads audio only through edytlab's local media server, which checks each file, and Tauri's general file protocol is off. Renders of projects with very many clips stay within the open-file limit.",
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
