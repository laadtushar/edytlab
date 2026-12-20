import {existsSync} from 'node:fs';
import {Config} from '@remotion/cli/config';

// Footage for a video goes in public/<slug>/ (staticFile('<slug>/<take>.mp4')).
Config.setPublicDir('public');

// Rendering needs a Chromium. Remotion v4 downloads its headless shell on first use; where that download is blocked,
// REMOTION_BROWSER_EXECUTABLE names any chrome-headless-shell. Playwright's preinstalled copy is the default if it is there.
const FALLBACK = '/opt/pw-browsers/chromium_headless_shell-1243/chrome-headless-shell-linux64/chrome-headless-shell';
const browser = process.env.REMOTION_BROWSER_EXECUTABLE ?? (existsSync(FALLBACK) ? FALLBACK : undefined);
if (browser) Config.setBrowserExecutable(browser);

Config.setConcurrency(Number(process.env.REMOTION_CONCURRENCY ?? 2));
Config.setCodec('h264');
Config.setPixelFormat('yuv420p');
Config.setColorSpace('bt709');
Config.setVideoImageFormat('png');
Config.setCrf(Number(process.env.REMOTION_CRF ?? 17));
Config.setOverwriteOutput(true);
