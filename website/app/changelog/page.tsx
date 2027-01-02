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
    version: "v0.14.0",
    date: "2027-01",
    summary: "Keyboard selection with I and O, setup cards for the speaker and stem models, a lock on switching projects during a take, longer MCP tool calls, and many fixes.",
    bullets: [
      "New: I and O set the selection's start and end at the playhead, and single-key shortcuts can be turned off in the shortcuts overlay (Ctrl/Cmd+/). When a speaker or stem model isn't downloaded yet, the chat shows a card that opens Settings to get it.",
      "Changed: while a take records or a timed recording is armed, New, Open and Save As are off, and a timed recording has its own Cancel. An MCP tool may run for up to two minutes, and Stop ends a running MCP tool call straight away. Settings is a proper dialog that Escape closes.",
      "Fixed: project files are written safely, over-long WAV files and chained Ogg files are handled with a clear message, Retry no longer repeats edits, Gemini no longer fails after its first tool call, MCP servers that print a banner connect, and mono HE-AAC files open as mono on Windows.",
    ],
  },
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
