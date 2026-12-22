import { GA_MEASUREMENT_ID } from "./consent";

/**
 * What this website runs to measure visits, as one phrase every page that
 * mentions it reuses, so no page can say more or less than `/privacy`.
 *
 * The site is a static export served by Cloudflare (`docs/agents/website.md`,
 * "Hosting") and loads no analytics script of its own: Vercel Web Analytics
 * and Speed Insights went with the move. The one optional measurement is
 * Google Analytics, in a build that has a measurement ID, and then only
 * after the visitor accepts it in the cookie banner (`lib/consent.ts`).
 * `lib/marketing-pages.test.ts` fails when a page states the site's
 * analytics in its own words instead of through this.
 */
export const SITE_ANALYTICS = GA_MEASUREMENT_ID
  ? "no analytics except Google Analytics, and that only if you accept it in the cookie banner"
  : "no analytics";
