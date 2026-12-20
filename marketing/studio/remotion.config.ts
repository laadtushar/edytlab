import {Config} from '@remotion/cli/config';

// Footage for a video goes in public/<slug>/ (staticFile('<slug>/<take>.mp4')).
Config.setPublicDir('public');

// Rendering uses Remotion's own headless shell, downloaded into node_modules/.remotion on first use: it carries the
// browser APIs and fixes Remotion is tested with (the remotion-render skill). Only where that download is blocked,
// REMOTION_BROWSER_EXECUTABLE names another chrome-headless-shell.
const browser = process.env.REMOTION_BROWSER_EXECUTABLE;
if (browser) Config.setBrowserExecutable(browser);

Config.setConcurrency(Number(process.env.REMOTION_CONCURRENCY ?? 2));
Config.setCodec('h264');
Config.setPixelFormat('yuv420p');
Config.setColorSpace('bt709');
Config.setVideoImageFormat('png');
Config.setCrf(Number(process.env.REMOTION_CRF ?? 17));
Config.setOverwriteOutput(true);
