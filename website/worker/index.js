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

import { parseRange, partsFor, sliceStream } from "./range.js";

// Each video's size in bytes, by path, and the size of the parts the build
// split it into (out/_ranges/<path>/<n>.bin), written by
// scripts/write-host-files.mjs. The asset response carries no Content-Length,
// and reading the whole file to count it would spend the free plan's CPU time.
import SIZES from "../.cloudflare/video-sizes.json";

const worker = {
  async fetch(request, env) {
    const asset = await env.ASSETS.fetch(request);
    if (asset.status !== 200 || !["GET", "HEAD"].includes(request.method)) return asset;

    const headers = new Headers(asset.headers);
    headers.set("Accept-Ranges", "bytes");
    const path = new URL(request.url).pathname;
    // Undefined for a path the build did not see, which is then served whole.
    const size = SIZES.files[path];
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
    asset.body?.cancel();
    if (request.method === "HEAD") {
      return new Response(null, { status: 206, headers });
    }
    // A FixedLengthStream makes the response carry Content-Length, as Vercel's
    // does, instead of being sent chunked. The bytes come from the parts that
    // hold the range: whole parts are piped by the runtime without running
    // this code per chunk, and only the first and last part are cut here, so
    // a seek near the end of a 10 MB file costs no more CPU than one near the
    // start.
    const { readable, writable } = new FixedLengthStream(end - start + 1);
    (async () => {
      for (const part of partsFor(start, end, SIZES.partSize, size)) {
        const res = await env.ASSETS.fetch(new URL(`/_ranges${path}/${part.index}.bin`, request.url));
        if (res.status !== 200 || !res.body) throw new Error(`missing part ${part.index} of ${path}`);
        const body = part.whole ? res.body : sliceStream(res.body, part.from, part.to);
        await body.pipeTo(writable, { preventClose: true });
      }
      await writable.close();
    })().catch((e) => writable.abort(e));
    return new Response(readable, { status: 206, headers });
  },
};

export default worker;
