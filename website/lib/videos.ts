/**
 * The videos on `/videos`: the launch video, five short vertical reels
 * and a short 16:9 clip of one feature, which are copies of files under
 * `marketing/`
 * (`videos`, below), and the four full demos, which are `lib/demos.ts`
 * and play from `public/demos/` (`demoVideos`). Every one of them has a
 * page of its own, `/videos/<slug>`, where it is the main content
 * (`watchVideos`); the demos also play on the home page and the DJ page,
 * without any structured data there.
 *
 * Each is a copy of a file under `marketing/`, where it is cut and kept,
 * placed in `public/videos/` so the site can serve it:
 *
 * - `<slug>.mp4`: byte-identical to `source`;
 * - `<slug>.jpg`: the poster, a frame of the video at `posterAt` seconds
 *   (`ffmpeg -ss <posterAt> -i <source> -frames:v 1 -vf scale=<w>:-2 -q:v 4`),
 *   shown until the reader presses play. With `preload="none"` it is the
 *   only part of a video a visitor downloads unasked. It is a frame of
 *   the app and carries no logo and no other product's imagery;
 * - `<slug>.vtt`: for a 16:9 video, its `.srt` converted to WebVTT
 *   (`lib/srt-to-vtt.ts`).
 *
 * `videos.test.ts` fails when a copy differs from its source (so a re-cut
 * in `marketing/` cannot leave the site stale), when the list and the
 * folder drift apart, and when a running time or size here is not the
 * file's own.
 *
 * Only the plain files are listed. The narrated cuts, `marketing/reels/audio/`,
 * `sfx/` and `marketing/archive/` carry ElevenLabs free-plan audio, which
 * is not licensed for commercial use. A reel here has the app's own sound
 * and nothing else.
 *
 * No video here is about one release. The v0.7.0 release video and its
 * three reels (from the v0.7.0 promo, retired from the tree on 2026-12-20
 * and kept in git history) were on the site until
 * v0.9.1, when a section of what an old release changed read as stale;
 * their pages and files now redirect to `/videos` (`next.config.mjs`,
 * pinned by `redirects.test.ts`). A video made for one release dates the
 * page the day the next one ships.
 *
 * A caption says what the video shows and nothing more, like the demos':
 * nothing that has not shipped, no counts, no ratings, no superlatives.
 */

import { DEMO_FRAME, demoPosterSrc, demoVideoSrc, demos } from "./demos";

/** What every video's own page needs, whichever folder its files are served from. */
export interface WatchVideo {
  /** Kebab-case. Names the files, and the page `/videos/<slug>`. */
  slug: string;
  /**
   * The launch video is 16:9; a reel is 9:16; a clip is a short 16:9
   * video of one feature, from `marketing/studio/out/`; a demo is a 1280
   * by 776 screen recording that plays from `public/demos/`.
   */
  kind: "launch" | "reel" | "clip" | "demo";
  title: string;
  /** What it shows, for the page. */
  caption: string;
  /**
   * One line for a card and for the top of a page: what happens, in the
   * words a visitor would use. No length ("a 21-second video of"), no
   * "real app" notes: those are `seconds` and `disclosure`.
   */
  blurb: string;
  /**
   * The one thing a viewer should know about how the video was made,
   * shown in small type wherever the video is (its card, its page): for
   * example "Cut from the full recording, with the app's own sound. Waits
   * sped up." A re-recording changes this line, not the layout that shows it.
   */
  disclosure: string;
  /** One sentence for the video's structured data, which a search result may show. */
  description: string;
  /** Running time in whole seconds (`ffprobe`, rounded). The test reads the file's own header. */
  seconds: number;
  /**
   * The day the video's file was first committed (`git log --diff-filter=A
   * --format=%cs -- <the .mp4>`). Each has been re-cut or re-filmed since,
   * under the same name.
   */
  uploadDate: string;
  /** The picture's size in pixels, as the file states it; the player's box is reserved from it. */
  width: number;
  height: number;
  /** For a 16:9 video: the `.srt` its WebVTT captions were converted from. */
  captionsSource?: string;
  /**
   * What happens, in order, for the watch page: moments of the video,
   * each at the second a cue of `momentsSource` starts. `momentsSource`
   * is the cue file the moments follow: a reel's `reel-*-cues.json` or a
   * demo's `demo-*-cues.json`, whose `onscreen` words the moments are, as
   * written, one for each cue; or an `.srt`, whose cues are the burned-in
   * words, which a moment describes in plain words (one moment may stand
   * for several cues, and the launch video's cues carry a count that the
   * page's copy leaves out). There is no voice-over in any of them.
   * `videos.test.ts` holds the times, and the words of a cue file's
   * moments, to the source, so a re-cut cannot leave this stale.
   */
  moments: readonly Moment[];
  momentsSource: string;
}

/**
 * A video that is a copy of a file under `marketing/`, placed in
 * `public/videos/`: the launch video, the reels and the clips.
 */
export interface SiteVideo extends WatchVideo {
  kind: "launch" | "reel" | "clip";
  /** The file this is a copy of, from the repository root. */
  source: string;
  /** Where in the video, in seconds, the poster frame was taken. */
  posterAt: number;
}

/** One of the four full demos, played from `public/demos/` (no copy). */
export interface DemoVideo extends WatchVideo {
  kind: "demo";
}

export interface Moment {
  /** Seconds from the start of the video. */
  at: number;
  text: string;
}

export const videos: readonly SiteVideo[] = [
  {
    slug: "launch-video",
    kind: "launch",
    title: "edytlab in a minute: from request to exported mix",
    blurb: "Describe a blend in plain English, hear the transition, then master and export the mix.",
    disclosure: "Real screen recordings of the app on short synthetic demo tracks. Waits sped up.",
    caption:
      "One DJ job from request to exported file, cut from the real recordings of the desktop app: the request is typed in plain English, the agent calls its tools and reports what it changed, you hear the blend, and the mix is mastered and exported as a WAV. Two more jobs follow, then how it works and an end card. Captions are available.",
    description:
      "A one-minute video of the edytlab desktop app: a DJ describes a blend in plain English, the agent calls its tools, and the mix is exported.",
    seconds: 54,
    uploadDate: "2026-12-21",
    width: 1920,
    height: 1080,
    source: "marketing/launch-video/out/launch-reddit.mp4",
    posterAt: 7,
    captionsSource: "marketing/launch-video/out/launch-reddit.srt",
    momentsSource: "marketing/launch-video/out/launch-reddit.srt",
    moments: [
      { at: 0.55, text: "Title: an open-source audio editor you drive in plain English." },
      { at: 4.35, text: "Step 1, describe it in plain English: a request is typed asking what tempo each track is, without changing anything yet." },
      { at: 9.05, text: "Step 2, the agent calls a tool: asked to time-stretch one track to the other's tempo and keep its pitch, it runs the Time stretch tool." },
      { at: 12.25, text: "Step 3, it reports what changed: the reply says the track was slowed to the other's tempo, 120 BPM, with its pitch kept, so the beats now line up." },
      { at: 16.15, text: "Step 4, describe the blend: fade one track out and the other in, with a low-pass filter on the outgoing track, which becomes three tool calls." },
      { at: 23.85, text: "Step 5, hear it: the transition plays in real time." },
      { at: 32.75, text: "Step 6, master and export: the tool calls run one after another and the mix is exported as a WAV." },
      { at: 36.25, text: "Also: hold the low end until the drop, with a high-pass filter." },
      { at: 38.15, text: "And a three-track mini-mix, with four-bar overlaps." },
      { at: 41.9, text: "How it works: your audio files stay on your computer and the app's own engine edits them; only the chat goes to the provider you choose." },
      { at: 49.1, text: "End card: free and open source (MIT), github.com/laadtushar/edytlab, edytlab.com." },
    ],
  },
  {
    slug: "reel-highlights",
    kind: "reel",
    title: "Highlights: three DJ jobs in a minute",
    blurb: "A moment from each of the three DJ jobs, in about a minute.",
    disclosure: "Cut from the full recordings, with the app's own sound. Waits sped up.",
    caption:
      "A moment from each of the three demos with the sound of the app: beatmatching two tracks and blending them with a crossfade and a low-pass on the outgoing track, extending an intro with a filter that opens into the drop, and a three-track mini-mix.",
    description:
      "A one-minute vertical video of the edytlab desktop app with a moment from three DJ jobs: a beatmatched blend, an extended intro and a three-track mini-mix.",
    seconds: 61,
    uploadDate: "2026-12-21",
    width: 1080,
    height: 1920,
    source: "marketing/reels/reel-highlights.mp4",
    posterAt: 9.7,
    moments: [
      { at: 0.0, text: "Describe the blend. Hear the mix." },
      { at: 2.5, text: "2 · Beatmatch" },
      { at: 7.3, text: "4 · Blend: crossfade, low-pass on the outgoing track" },
      { at: 12.1, text: "Listen: the transition, from 0:12" },
      { at: 20.833, text: "2 · Extend the intro, then add a filter that opens into the drop" },
      { at: 25.633, text: "2 · Extend the intro, then add a filter that opens into the drop" },
      { at: 30.433, text: "Listen: the low end arrives at the drop (0:31)" },
      { at: 39.633, text: "1 · Match every track to one tempo" },
      { at: 44.433, text: "2 · Sequence with 4-bar overlaps" },
      { at: 49.233, text: "Listen: Midnight Drive into Solar Flare (0:23)" },
      { at: 58.467, text: "edytlab · Free, open source · edytlab.com · macOS · Windows · Linux" },
    ],
    momentsSource: "marketing/reels/reel-highlights-cues.json",
  },
  {
    slug: "reel-teaser",
    kind: "reel",
    title: "Teaser: ask for a blend, hear the result",
    blurb: "Ask for a blend and hear the result, in fifteen seconds.",
    disclosure: "Cut from the full recordings, with the app's own sound. Waits sped up.",
    caption:
      "Fifteen seconds: a request for a blend, the beatmatch, the crossfade with a low-pass on the outgoing track, and a few seconds of the transition you can hear.",
    description:
      "A fifteen-second vertical video of the edytlab desktop app: a request for a blend, the beatmatch, the crossfade and a few seconds of the result.",
    seconds: 15,
    uploadDate: "2026-12-21",
    width: 1080,
    height: 1920,
    source: "marketing/reels/reel-teaser.mp4",
    posterAt: 4,
    moments: [
      { at: 0.0, text: "Ask for the blend." },
      { at: 2.5, text: "2 · Beatmatch" },
      { at: 5.2, text: "4 · Blend: crossfade, low-pass on the outgoing track" },
      { at: 7.9, text: "Listen: the transition, from 0:12" },
      { at: 12.4, text: "edytlab · Free, open source · edytlab.com · macOS · Windows · Linux" },
    ],
    momentsSource: "marketing/reels/reel-teaser-cues.json",
  },
  {
    slug: "reel-beatmatched-transition",
    kind: "reel",
    title: "Beatmatch and blend two tracks (short reel)",
    blurb: "Beatmatch two tracks, blend them and export a mix at streaming loudness.",
    disclosure: "Cut from the full recording, with the app's own sound. Waits sped up.",
    caption:
      "Midnight Drive into Neon Rush: what the two tracks are, the beatmatch, lining up the overlap, the crossfade with a low-pass on the outgoing track, both listening moments, mastering for streaming (asked for −14 LUFS), and the exported WAV.",
    description:
      "A vertical video of the edytlab desktop app: two tracks are beatmatched, blended with a crossfade and a low-pass, mastered for streaming and exported as a WAV.",
    seconds: 50,
    uploadDate: "2026-12-21",
    width: 1080,
    height: 1920,
    source: "marketing/reels/reel-beatmatched-transition.mp4",
    posterAt: 9,
    moments: [
      { at: 0.0, text: "Beatmatch two tracks. Just ask." },
      { at: 2.5, text: "1 · What am I working with?" },
      { at: 7.3, text: "2 · Beatmatch" },
      { at: 12.1, text: "3 · Line up the overlap" },
      { at: 16.9, text: "4 · Blend: crossfade, low-pass on the outgoing track" },
      { at: 21.7, text: "Listen: the transition, from 0:12" },
      { at: 31.933, text: "5 · Master for streaming" },
      { at: 36.733, text: "The mastered mix, from 0:20" },
      { at: 43.467, text: "Done: midnight-into-neon.wav, 0:50" },
      { at: 47.467, text: "edytlab · Free, open source · edytlab.com · macOS · Windows · Linux" },
    ],
    momentsSource: "marketing/reels/reel-beatmatched-transition-cues.json",
  },
  {
    slug: "reel-extended-club-intro",
    kind: "reel",
    title: "Extend an intro for mixing (short reel)",
    blurb: "Make a sixteen-bar intro from the first eight bars and hear the drop arrive.",
    disclosure: "Cut from the full recording, with the app's own sound. Waits sped up.",
    caption:
      "Solar Flare: its tempo and bar length, the drums-only first eight bars repeated to make a 16-bar intro, a filter that opens into the drop, a fade-in and the export, with a listening moment where the low end arrives at the drop.",
    description:
      "A vertical video of the edytlab desktop app: a track's first eight bars become a 16-bar intro, a high-pass opens into the drop, and it is exported.",
    seconds: 39,
    uploadDate: "2026-12-21",
    width: 1080,
    height: 1920,
    source: "marketing/reels/reel-extended-club-intro.mp4",
    posterAt: 14,
    moments: [
      { at: 0.0, text: "Extend an intro. Just ask." },
      { at: 2.5, text: "1 · Tempo and bar length" },
      { at: 7.3, text: "2 · Extend the intro, then add a filter that opens into the drop" },
      { at: 12.1, text: "2 · Extend the intro, then add a filter that opens into the drop" },
      { at: 16.9, text: "3 · Fade in and export" },
      { at: 21.7, text: "Listen: the low end arrives at the drop (0:31)" },
      { at: 32.3, text: "Done: solar-flare-extended-intro.wav, a 16-bar intro" },
      { at: 36.367, text: "edytlab · Free, open source · edytlab.com · macOS · Windows · Linux" },
    ],
    momentsSource: "marketing/reels/reel-extended-club-intro-cues.json",
  },
  {
    slug: "reel-mini-mix",
    kind: "reel",
    title: "A three-track mini-mix (short reel)",
    blurb: "Three tracks, one mix: match the tempo, overlap the transitions and export.",
    disclosure: "Cut from the full recording, with the app's own sound. Waits sped up.",
    caption:
      "Three tracks matched to one tempo, sequenced with four-bar overlaps, brought to about the same loudness with a limiter on the master, both transitions heard, and the mix exported as a WAV.",
    description:
      "A vertical video of the edytlab desktop app: three tracks are matched to one tempo, joined with overlapping crossfades, loudness-matched and exported as a mix.",
    seconds: 42,
    uploadDate: "2026-12-21",
    width: 1080,
    height: 1920,
    source: "marketing/reels/reel-mini-mix.mp4",
    posterAt: 9.5,
    moments: [
      { at: 0.0, text: "Build a mini-mix. Just ask." },
      { at: 2.5, text: "1 · Match every track to one tempo" },
      { at: 7.3, text: "2 · Sequence with 4-bar overlaps" },
      { at: 12.1, text: "3 · Match loudness, limit the master" },
      { at: 16.9, text: "Listen: Midnight Drive into Solar Flare (0:23)" },
      { at: 23.633, text: "Listen: Solar Flare into Neon Rush (0:47)" },
      { at: 30.333, text: "4 · Export the mix" },
      { at: 35.133, text: "Done: mini-mix-124bpm.wav, 1:20" },
      { at: 39.067, text: "edytlab · Free, open source · edytlab.com · macOS · Windows · Linux" },
    ],
    momentsSource: "marketing/reels/reel-mini-mix-cues.json",
  },
  {
    slug: "apple-lossless-on-linux",
    kind: "clip",
    title: "Apple Lossless opens on Linux",
    blurb: "Drag an Apple Lossless file in from the file manager on Linux and it opens and plays.",
    disclosure: "A real screen recording of the app on a short synthetic demo track. No assistant involved.",
    caption:
      "An Apple Lossless .m4a is dragged from a Linux file manager into the app's window. The track opens with its waveform, with nothing converted first, then plays with the app's own sound. Captions are available.",
    description:
      "A fifteen-second video of the edytlab desktop app on Linux: an Apple Lossless file dragged in from the file manager opens and plays.",
    seconds: 15,
    uploadDate: "2026-12-21",
    width: 1920,
    height: 1080,
    source: "marketing/studio/out/apple-lossless-on-linux/apple-lossless-on-linux-16x9.mp4",
    posterAt: 9,
    captionsSource: "marketing/studio/out/apple-lossless-on-linux/apple-lossless-on-linux-16x9.srt",
    momentsSource: "marketing/studio/out/apple-lossless-on-linux/apple-lossless-on-linux-16x9.srt",
    moments: [
      { at: 0, text: "A file manager beside the app, showing one Apple Lossless file: you ripped your CDs to Apple Lossless." },
      { at: 2.033, text: "Then you moved to Linux: the file is dragged from the file manager into the app's window." },
      { at: 7.767, text: "It just opens: the track and its waveform are in the timeline, and it plays." },
    ],
  },
];

/**
 * The four full demos as videos with a page of their own. Everything
 * but the moments comes from `lib/demos.ts`, so the page, the card on
 * the home page and the DJ page cannot say different things; the files
 * are the demos' own in `public/demos/`, not copies.
 *
 * The moments are each demo's caption cues, `onscreen` as written, from
 * `marketing/reels/demo-<slug>-cues.json` (its `narration` lines belong
 * to an earlier take and are not read). The demos' videos have the app's
 * own sound and no voice-over.
 */
const DEMO_MOMENTS: Record<string, readonly Moment[]> = {
  "dj-beatmatched-transition": [
    { at: 0.0, text: "A DJ blends Midnight Drive into Neon Rush" },
    { at: 2.467, text: "Open the tracks" },
    { at: 10.467, text: "Before: both tracks from the top, at different tempos" },
    { at: 27.333, text: "1 · What am I working with?" },
    { at: 47.467, text: "2 · Beatmatch" },
    { at: 64.133, text: "3 · Line up the overlap" },
    { at: 81.0, text: "4 · Blend: crossfade, low-pass on the outgoing track" },
    { at: 109.667, text: "Listen: the transition, from 0:12" },
    { at: 137.0, text: "5 · Master for streaming" },
    { at: 177.6, text: "6 · Export" },
    { at: 199.4, text: "The mastered mix, from 0:20" },
    { at: 220.867, text: "Done: midnight-into-neon.wav, 0:50" },
  ],
  "dj-extended-club-intro": [
    { at: 0.0, text: "A DJ makes a mixable intro for Solar Flare" },
    { at: 2.267, text: "Open the tracks" },
    { at: 9.133, text: "Before: the original intro" },
    { at: 25.8, text: "1 · Tempo and bar length" },
    { at: 43.6, text: "2 · Extend the intro, then add a filter that opens into the drop" },
    { at: 72.267, text: "3 · Fade in and export" },
    { at: 118.067, text: "Listen: the new intro fades in" },
    { at: 136.067, text: "Listen: the low end arrives at the drop (0:31)" },
    { at: 153.4, text: "Done: solar-flare-extended-intro.wav, a 16-bar intro" },
  ],
  "dj-mini-mix": [
    { at: 0.0, text: "A DJ builds a three-track mini-mix at one tempo" },
    { at: 2.2, text: "Open the tracks" },
    { at: 10.267, text: "1 · Match every track to one tempo" },
    { at: 26.533, text: "2 · Sequence with 4-bar overlaps" },
    { at: 54.133, text: "3 · Match loudness, limit the master" },
    { at: 89.133, text: "Listen: Midnight Drive into Solar Flare (0:23)" },
    { at: 112.533, text: "Listen: Solar Flare into Neon Rush (0:47)" },
    { at: 130.8, text: "4 · Export the mix" },
    { at: 149.333, text: "Done: mini-mix-124bpm.wav, 1:20" },
  ],
  "dj-one-prompt-transition": [
    { at: 0.0, text: "One sentence. One DJ transition." },
    { at: 2.2, text: "Open the tracks" },
    { at: 9.867, text: "One request" },
    { at: 40.8, text: "Listen: the transition, from 0:12" },
  ],
};

/** The demos' `blurb` and `disclosure`: `lib/demos.ts` is shared with the home page, which has its own words. */
const DEMO_COPY: Record<string, { blurb: string; disclosure: string }> = {
  "dj-beatmatched-transition": {
    blurb: "Bring two tracks to the same tempo, line up the bars and blend them with a crossfade.",
    disclosure: "Recorded in the real app with Claude, on short synthetic demo tracks. Waits sped up.",
  },
  "dj-extended-club-intro": {
    blurb: "Turn an eight-bar intro into a sixteen-bar one and open a filter into the drop.",
    disclosure: "Recorded in the real app with Claude, on short synthetic demo tracks. Waits sped up.",
  },
  "dj-mini-mix": {
    blurb: "Match three tracks to one tempo, join them with overlapping crossfades and export the mix.",
    disclosure: "Recorded in the real app with Claude, on short synthetic demo tracks. Waits sped up.",
  },
  "dj-one-prompt-transition": {
    blurb: "Ask for the whole transition in one sentence and hear it play.",
    disclosure: "Recorded in the real app with Claude, on short synthetic demo tracks. Waits sped up.",
  },
};

export const demoVideos: readonly DemoVideo[] = demos.map((d) => ({
  slug: d.slug,
  kind: "demo",
  title: d.title,
  caption: d.caption,
  blurb: DEMO_COPY[d.slug]?.blurb ?? d.description,
  disclosure: DEMO_COPY[d.slug]?.disclosure ?? "Recorded in the real app. Waits sped up.",
  description: d.description,
  seconds: d.seconds,
  uploadDate: d.uploadDate,
  width: DEMO_FRAME.width,
  height: DEMO_FRAME.height,
  momentsSource: `marketing/reels/demo-${d.slug}-cues.json`,
  moments: DEMO_MOMENTS[d.slug] ?? [],
}));

/** The launch video and the reels, split the way the hub lays them out. */
export const launchVideo = videos.find((v) => v.kind === "launch") as SiteVideo;
export const reels: readonly SiteVideo[] = videos.filter((v) => v.kind === "reel");
/** Short 16:9 videos of one feature each. */
export const clips: readonly SiteVideo[] = videos.filter((v) => v.kind === "clip");

/**
 * The reels the hub shows as cards: four, so the grid is two across on a
 * phone and four across from `lg` with no card alone in a row. The teaser
 * is left off because its content is in the highlights reel; it keeps its
 * page, its sitemap entry and its file, and the other reels' pages still
 * offer it.
 */
export const hubReels: readonly SiteVideo[] = reels.filter((v) => v.slug !== "reel-teaser");

/** Every video that has a page of its own, in the hub's order. */
export const watchVideos: readonly WatchVideo[] = [launchVideo, ...demoVideos, ...clips, ...reels];

/** The videos the hub lists, in its order: the ones with a card (the teaser has a page but no card). */
export const hubVideos: readonly WatchVideo[] = [launchVideo, ...demoVideos, ...clips, ...hubReels];

export const getVideo = (slug: string): WatchVideo | undefined => watchVideos.find((v) => v.slug === slug);

/** Where a video's files are served from: `public/videos/`, or `public/demos/` for a demo. */
export const VIDEOS_PATH = "/videos";
const folderOf = (slug: string) => (demoVideos.some((d) => d.slug === slug) ? "/demos" : VIDEOS_PATH);

export const videoSrc = (slug: string) => (folderOf(slug) === "/demos" ? demoVideoSrc(slug) : `${VIDEOS_PATH}/${slug}.mp4`);
export const videoPosterSrc = (slug: string) =>
  folderOf(slug) === "/demos" ? demoPosterSrc(slug) : `${VIDEOS_PATH}/${slug}.jpg`;
export const videoCaptionsSrc = (slug: string) => `${VIDEOS_PATH}/${slug}.vtt`;
/** The video's own page: `/videos/<slug>`, where it is the main content. */
export const videoPath = (slug: string) => `${VIDEOS_PATH}/${slug}`;

/** A running time as the card shows it: 62 is "1:02". */
export const formatDuration = (seconds: number) =>
  `${Math.floor(seconds / 60)}:${String(Math.round(seconds % 60)).padStart(2, "0")}`;

/** A moment's time as the page shows it, to the whole second it falls in: 20.867 is "0:20". */
export const formatMoment = (at: number) =>
  `${Math.floor(at / 60)}:${String(Math.floor(at % 60)).padStart(2, "0")}`;

/** A card's title: the page's title without the "(short reel)" that tells it apart from the demo it was cut from. */
export const cardTitle = (video: WatchVideo) => video.title.replace(/(?<!\s)\s*\(short reel\)$/i, "");

/**
 * A caption or a moment as a viewer reads it: without the tracker
 * numbers, "(#596)", that the repository's notes carry and a visitor has
 * no use for.
 */
export const forViewers = (text: string) => text.replace(/(?<!\s)\s*\(#\d+(?:,\s*#\d+)*\)/g, "");

/**
 * The videos to offer after this one: three of the same shape (landscape
 * or vertical), four for a reel so a four-column row is full. Its own
 * kind first, starting after it in the list and wrapping round, so each
 * page leads to a different neighbour; then the other kinds.
 */
export function relatedVideos(video: WatchVideo): WatchVideo[] {
  const wanted = video.kind === "reel" ? 4 : 3;
  const vertical = video.height > video.width;
  const sameShape = watchVideos.filter((v) => v.slug !== video.slug && v.height > v.width === vertical);
  const at = watchVideos.indexOf(video);
  const byDistance = (a: WatchVideo, b: WatchVideo) => {
    const d = (v: WatchVideo) => (watchVideos.indexOf(v) - at + watchVideos.length) % watchVideos.length;
    return d(a) - d(b);
  };
  const sameKind = sameShape.filter((v) => v.kind === video.kind).sort(byDistance);
  const others = sameShape.filter((v) => v.kind !== video.kind);
  return [...sameKind, ...others].slice(0, wanted);
}
