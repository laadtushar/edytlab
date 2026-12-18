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
    version: "v0.9.5",
    date: "2026-12",
    summary: "Crossfades, declip and span repair, marker-driven edits, and chapter files.",
    bullets: [
      "New: crossfade joins two clips with an editable fade; declip repairs clipped peaks and repair_span rebuilds a short damaged span; paulstretch stretches audio far past what time_stretch allows, for ambient textures; edit_at_markers cuts, deletes, silences, splits or joins between named markers. time_stretch takes end_factor and pitch_shift takes end_semitones, to ramp a tempo or pitch over a range. Three mastering skills for live, genre and lo-fi targets. 115 tools.",
      "New: export_labels writes chapter files from your markers (Podlove chapters JSON or a CUE sheet). export_multiple with regions: true writes one WAV per region marker. eq takes graphic, ten gains at the octave centres from 31.5 Hz to 16 kHz. Settings → Account has a Send crash reports switch, off by default; nothing is sent until you turn it on.",
      "Changed: every dialog and overlay shares one focus and Escape behaviour, with focus kept inside and restored on close. Fixed: the punch-in monitor no longer holds both renders in memory, and an exact zero at the first sample counts as a zero crossing; stem separation gives back its memory on Linux.",
    ],
  },
  {
    version: "v0.9.4",
    date: "2026-11",
    summary: "Punch in over a take, split a mix into stems, and import M4A.",
    bullets: [
      "New: Punch replaces one region of a track with a new take while you hear the rest of the mix; you set the delay for your speakers and microphone once in Settings → Audio. separate_stems splits a track into vocals, drums, bass and other on this computer, after you download the stem model (about 171 MB) in Settings → Account.",
      "New: M4A/AAC files import on macOS and Windows, through the system's own decoder. render_final exports AIFF and OGG (Opus), and the whole session or just a range of it. export_transcript writes SRT, WebVTT or text, and transcript_to_markers adds timeline markers. New tools: find_markers, add_markers, edit_markers, delete_markers, join_clips, align_end_to_end, reorder_tracks, mute_all_tracks and wah_wah; fade curves, shelving EQ bands, multi-tap echo, and snap-to-zero-crossing on the cut tools.",
      "Changed: recording delays you measured or typed in an earlier version read as not measured, because the audio library was updated (cpal 0.18); measure again in Settings → Audio before you punch in. Fixed: a punch-in take is applied only to the project it was recorded in, never to a copy of it; a track's transcript moves with the track on time_shift and move_clip, exports are refused inside the project's own folders, Save As no longer calls a copy working when a generated tone is missing from it, and Escape closes the template picker.",
    ],
  },
  {
    version: "v0.9.3",
    date: "2026-10",
    summary: "Measure loudness, find who speaks when, and import more formats.",
    bullets: [
      "New: measure reports loudness, peaks, noise floor and clipping, with an ACX check. diarize finds who speaks when, on this computer, after you download its 33 MB speaker model in Settings → Account.",
      "New: generate_click_track, generate_chirp and generate_dtmf make click tracks, sweeps and keypad tones. AIFF and Opus (mono and stereo) files import.",
      "Fixed: the loudness-master skill no longer raises gain after the limiter.",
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
