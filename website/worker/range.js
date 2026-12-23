/**
 * The pure parts of worker/index.js, apart so `lib/hostFiles.test.ts` can run
 * them without the build's video sizes or the Workers runtime.
 */

/** `{ start, end }` (inclusive) for one range of a `size`-byte file, `null` to send it whole, `"bad"` for 416. */
export function parseRange(header, size) {
  if (!header) return null;
  const m = /^bytes=(\d*)-(\d*)$/.exec(header.trim());
  if (!m) return null;
  const [, a, b] = m;
  if (a === "" && b === "") return null;
  if (a === "") {
    const n = Number(b);
    if (n === 0) return "bad";
    return { start: Math.max(0, size - n), end: size - 1 };
  }
  const start = Number(a);
  if (start >= size) return "bad";
  const end = b === "" ? size - 1 : Math.min(Number(b), size - 1);
  if (end < start) return null;
  return { start, end };
}

/** The bytes `start`..`end` (inclusive) of a stream, read once, never held whole. */
export function sliceStream(body, start, end) {
  let offset = 0;
  return body.pipeThrough(
    new TransformStream({
      transform(chunk, controller) {
        const from = Math.max(start - offset, 0);
        const to = Math.min(end + 1 - offset, chunk.byteLength);
        offset += chunk.byteLength;
        if (from < to) controller.enqueue(chunk.subarray(from, to));
        if (offset > end) controller.terminate();
      },
    }),
  );
}

/**
 * The parts of a file split into `partSize`-byte pieces that hold bytes
 * `start`..`end` (inclusive): each part's index and the first and last byte
 * wanted from it, with `whole` set when every byte of the part is wanted.
 */
export function partsFor(start, end, partSize, size) {
  const parts = [];
  for (let i = Math.floor(start / partSize); i <= Math.floor(end / partSize); i++) {
    const partStart = i * partSize;
    const partEnd = Math.min(partStart + partSize, size) - 1;
    const from = Math.max(start, partStart) - partStart;
    const to = Math.min(end, partEnd) - partStart;
    parts.push({ index: i, from, to, whole: from === 0 && to === partEnd - partStart });
  }
  return parts;
}
