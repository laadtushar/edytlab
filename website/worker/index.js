/**
 * Byte ranges for the site's videos.
 *
 * Workers static assets answer a `Range` request with `200` and the whole
 * file, without `Accept-Ranges` (https://developers.cloudflare.com/workers/static-assets/billing-and-limitations/#range-requests).
 * Safari will not play a `<video>` from a server that does that, and every
 * browser needs ranges to seek before the file has loaded. Vercel served
 * them (`206`, `Accept-Ranges: bytes`), so `wrangler.jsonc` sends only the
 * `.mp4` paths here (`run_worker_first`) and this cuts the asked-for bytes
 * out of the asset. Everything else is served by static assets directly and
 * never runs this code.
 *
 * One range per request (`bytes=a-b`, `bytes=a-`, `bytes=-n`), which is
 * what browsers send for media. A request with several ranges gets the
 * whole file, which RFC 9110 §14.2 allows; an unsatisfiable range gets
 * `416` with `Content-Range: bytes *\/<size>`.
 */

import { parseRange, sliceStream } from "./range.js";

// Each video's size in bytes, by path, written by scripts/write-host-files.mjs
// when the site is built. The asset response carries no Content-Length, and
// reading the whole file to count it would spend the free plan's CPU time.
import SIZES from "../.cloudflare/video-sizes.json";

const worker = {
  async fetch(request, env) {
    const asset = await env.ASSETS.fetch(request);
    if (asset.status !== 200 || !["GET", "HEAD"].includes(request.method)) return asset;

    const headers = new Headers(asset.headers);
    headers.set("Accept-Ranges", "bytes");
    const size = SIZES[new URL(request.url).pathname] ?? Number(asset.headers.get("Content-Length"));
    // `If-Range` names the version the client already holds part of; when it
    // is not this one, the client needs the whole new file (RFC 9110 §13.1.5).
    const ifRange = request.headers.get("If-Range");
    const fresh = !ifRange || ifRange === asset.headers.get("ETag");
    // Range applies to GET only; a HEAD gets the whole file's headers (RFC 9110 §14.2).
    const range = request.method === "GET" && fresh && Number.isFinite(size) && size > 0 ? parseRange(request.headers.get("Range"), size) : null;

    if (range === null) {
      if (Number.isFinite(size) && size > 0) headers.set("Content-Length", String(size));
      if (request.method === "HEAD" || !asset.body || !headers.has("Content-Length")) {
        return new Response(asset.body, { status: 200, headers });
      }
      const { readable, writable } = new FixedLengthStream(size);
      asset.body.pipeTo(writable);
      return new Response(readable, { status: 200, headers });
    }
    if (range === "bad") {
      asset.body?.cancel();
      headers.set("Content-Range", `bytes */${size}`);
      headers.delete("Content-Length");
      return new Response(null, { status: 416, headers });
    }

    const { start, end } = range;
    headers.set("Content-Range", `bytes ${start}-${end}/${size}`);
    headers.set("Content-Length", String(end - start + 1));
    if (request.method === "HEAD" || !asset.body) {
      asset.body?.cancel();
      return new Response(null, { status: 206, headers });
    }
    // A FixedLengthStream makes the response carry Content-Length, as Vercel's
    // does, instead of being sent chunked.
    const { readable, writable } = new FixedLengthStream(end - start + 1);
    sliceStream(asset.body, start, end).pipeTo(writable);
    return new Response(readable, { status: 206, headers });
  },
};

export default worker;
