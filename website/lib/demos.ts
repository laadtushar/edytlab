/**
 * The demo videos: screen recordings of the desktop app, with Claude as
 * the agent, played in the home page's `#demos` section and linked from
 * the root README.
 *
 * Each entry names two files by its slug, both in `public/demos/`:
 *
 * - `<slug>.mp4` — H.264 video with AAC sound, so it plays wherever
 *   `<video>` does;
 * - `<slug>.jpg` — the poster, shown until the reader presses play.
 *   It is the only part of the demo a visitor downloads unasked, and it
 *   loads lazily (`FeaturedVideo`'s `lazy`).
 *
 * `demos.test.ts` fails when either file is missing for an entry, and
 * when an `.mp4` in that folder has no entry here, so the list and the
 * folder cannot drift apart.
 *
 * A caption says what the recording shows and nothing more, and nothing
 * that changes with a release (a version, a count, a model name, an analysis
 * reading): see `marketing/README.md`, "Evergreen media rules". It sits next
 * to a video anyone can watch, so a claim the video does not back up is
 * caught by the first reader who presses play.
 */

export interface Demo {
  /** Kebab-case. Names both files in `public/demos/`. */
  slug: string;
  title: string;
  caption: string;
  /** Running time shown on the card, such as "1:42". Omit until known. */
  duration?: string;
  /**
   * One sentence for the video's structured data (`videoObjectJsonLd`),
   * which a search result may show. Shorter than the caption and held to
   * the same rule: it says what the recording shows and nothing more.
   */
  description: string;
  /**
   * The running time in whole seconds, as the file itself states it
   * (`ffprobe -show_entries format=duration`, rounded). `demos.test.ts`
   * reads the length out of the `.mp4` and fails when this disagrees, so
   * a re-recording cannot leave a stale figure in the structured data.
   */
  seconds: number;
  /**
   * The day the current recording was committed, as `YYYY-MM-DD`. It
   * moves when a demo is re-recorded under the same name (owner decision,
   * 2026-12-21), so a search result dates the footage it shows.
   */
  uploadDate: string;
}

export const demos: readonly Demo[] = [
  {
    slug: "dj-beatmatched-transition",
    title: "Beatmatch and blend two tracks",
    caption:
      "A DJ asks for the two tracks' tempos, then Claude time-stretches Neon Rush to Midnight Drive's tempo, keeping its pitch, starts it under Midnight Drive's last 8 bars, and blends the two with a crossfade and a low-pass filter on the outgoing track. The mix is mastered for streaming and exported as a WAV. Playbacks are in real time.",
    duration: "3:45",
    description:
      "A screen recording of the edytlab desktop app: a DJ has Claude match one track's tempo to another's, blend the two with a crossfade and a low-pass, master the mix and export a WAV.",
    seconds: 225,
    uploadDate: "2026-12-21",
  },
  {
    slug: "dj-extended-club-intro",
    title: "Extend an intro for mixing",
    caption:
      "A DJ asks for Solar Flare's tempo and bar length without changing anything. Claude then extends the drums-only intro with a copy of its first 8 bars, adds a high-pass filter that holds the low end back until the drop, fades in the first 4 bars and exports a WAV. Playbacks are in real time.",
    duration: "2:38",
    description:
      "A screen recording of the edytlab desktop app: a DJ asks Claude for a track's tempo and bar length, then has its first 8 bars copied to make a 16-bar intro, and exports a WAV.",
    seconds: 158,
    uploadDate: "2026-12-21",
  },
  {
    slug: "dj-mini-mix",
    title: "A three-track mini-mix",
    caption:
      "A DJ builds a warm-up mix from three tracks. Claude time-stretches them to one tempo, keeping their pitch, overlaps each pair by about 4 bars with a crossfade, is asked to bring each track to about −14 LUFS and to put a limiter on the master, then exports the mix as a WAV. Playbacks are in real time.",
    duration: "2:34",
    description:
      "A screen recording of the edytlab desktop app: a DJ has Claude bring three tracks to one tempo, join them with overlapping crossfades, match their loudness and export the mix as a WAV.",
    seconds: 154,
    uploadDate: "2026-12-21",
  },
  {
    slug: "dj-one-prompt-transition",
    title: "One sentence, one transition",
    caption:
      "A DJ asks for a whole transition in one sentence. Claude time-stretches Neon Rush to Midnight Drive's tempo, keeping its pitch, starts it at 16 seconds, fades Midnight Drive out and Neon Rush in over the next 16 seconds, and puts a low-pass filter on Midnight Drive until it ends. The transition then plays in real time.",
    duration: "1:12",
    description:
      "A screen recording of the edytlab desktop app: in one sentence, a DJ has Claude stretch one track to another's tempo and blend the two with fades and a low-pass, then plays the transition.",
    seconds: 72,
    uploadDate: "2026-12-21",
  },
];

/** Where the files are served from — `public/demos/` in the source tree. */
export const DEMOS_PATH = "/demos";

export const demoVideoSrc = (slug: string) => `${DEMOS_PATH}/${slug}.mp4`;
export const demoPosterSrc = (slug: string) => `${DEMOS_PATH}/${slug}.jpg`;

/**
 * The frame every demo is laid out at, before the video has loaded a
 * byte. The recordings are captures of the app's content area at
 * 1280×776; reserving that box up front is what stops the page jumping
 * when a poster arrives. A recording at another ratio is letterboxed
 * inside the box rather than resizing it.
 */
export const DEMO_FRAME = { width: 1280, height: 776 } as const;
