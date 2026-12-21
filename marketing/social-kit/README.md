# Social kit, 2026-10-10

Copy for launching edytlab v0.9.5. It was written from the repository and checked line by line against it on 2026-10-10; the version, release-note and issue-state lines were updated for v0.5.0 on 2026-10-11, for v0.6.0 on 2026-10-16 and for v0.7.0 on 2026-10-22 (the tool count, the issue states, the newsletter and Discord text, and the LinkedIn renders were re-checked against the repository and the GitHub release that day) and for v0.9.0 on 2026-10-25 (the version and download lines, the provider lists, which now read six API providers plus your ChatGPT plan, a preview, and the transcription lines; the request-size figures are still the ones measured on v0.7.0) for v0.9.1 on 2026-10-25 (the version and download lines) and for v0.9.2 on 2026-10-26 (the version and download lines, the newsletter, Discord and X-thread release text, and what transcription was checked on) and for v0.9.3 on 2026-10-27 (the version, download and crate-count lines, the newsletter, Discord and X-thread release text, the good-first-issue and issue-state lines) and for v0.9.4 on 2026-11-02, before its release was published (the version, download and tool-count lines, every stem-separation line, the newsletter, Discord and X-thread release text, and the r/opensource issue lines; LinkedIn post 5 is marked out of date and was not re-rendered, see `linkedin/README.md`). The website recordings were re-made on 2026-10-11 on a development build just before v0.6.0, in the violet look the app has had since v0.6.0, and the demo lines here follow them; the reels were re-cut from those recordings (#590). The same rules apply as in [`../README.md`](../README.md): stem separation (it works from v0.9.4, after the user downloads the stem model) only with "the stems are estimates", transcription (it works from v0.8.0, after the user downloads the speech model) only with what it was checked on (one short synthetic recording and about 16 minutes of English audiobook speech), the installers are called unsigned wherever a download is mentioned, and the demo tracks are described as synthetic loops. Updated for v0.9.5 on 2026-12-18 (the version and download lines, the tool count (115) and the crate count (18), the privacy lines for the opt-in crash reports); the v0.9.4 feature announcements (punch-in, stems, M4A) still describe v0.9.4 and were not rewritten.

| File | What it is |
|---|---|
| [`linkedin-posts.md`](linkedin-posts.md) | Five LinkedIn posts, each with a reel to attach and a comment to pin |
| [`instagram.md`](instagram.md) | Captions, hashtags, on-screen hook text and alt text for the five reels; story frames; bio line |
| [`reddit.md`](reddit.md) | Six posts: r/DJs, r/WeAreTheMusicMakers, r/edmproduction, r/opensource, r/LocalLLaMA, r/rust, each with a note on that subreddit's self-promotion rules |
| [`more.md`](more.md) | X thread and single post, Bluesky, Mastodon, TikTok and Shorts captions, a YouTube description with chapters, Show HN, and a newsletter and Discord announcement |
| [`calendar.md`](calendar.md) | A two-week posting plan, written for Monday 12 October; the relaunch starts Tuesday 27 October |
| [`linkedin/`](linkedin/README.md) | The visuals for the five LinkedIn posts, in the website's design: a 1200x1200 image for each post, a seven-page carousel PDF for post 3, the templates, the staged app screenshots and the scripts that render them |
| [`artifact/`](artifact/) | The source of the copy-and-paste page: `node artifact/build.mjs` writes `artifact/social-kit.html` from the five files above, with a copy button and a platform-limit meter on every post |

The videos the copy refers to are in [`../reels/`](../reels/README.md).

**Decide before posting:**
- The "good first issue" offer: #846 to #850 are done (#846 to #848 ship in v0.9.4), and no open issue had the label on 2026-11-02 or on 2026-12-21. Name an issue only after one is labelled.
- Mentioning Claude Code.
- The hosted-option line in the r/opensource post.
- The ElevenLabs licence, when the narrated reels are regenerated (the plain reels carry no ElevenLabs audio).
