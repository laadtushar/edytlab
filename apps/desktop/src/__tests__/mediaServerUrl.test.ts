// @vitest-environment node
/**
 * The desktop's media server URLs (#1220): `commands/media.rs` decodes the
 * `p` query with `percent_decode_str`, which leaves `+` as it is, and refuses
 * a query holding `&` or `#`. `encodeURIComponent` escapes all three, so any
 * path the asset scope allows, Windows ones included, travels intact.
 */

import { describe, expect, it } from "vitest";

import { mediaServerUrl } from "../lib/transport/tauri";

const BASE = "http://127.0.0.1:5000/0123abcd";

describe("mediaServerUrl", () => {
  it("puts the encoded path in the file route under the base", () => {
    expect(mediaServerUrl(BASE, "/home/a b/mix.wav")).toBe(`${BASE}/file?p=%2Fhome%2Fa%20b%2Fmix.wav`);
  });

  it("escapes what the server would misread", () => {
    const url = mediaServerUrl(BASE, "/x/a+b&c#d.wav");
    const query = url.slice(`${BASE}/file?p=`.length);
    expect(query).not.toMatch(/[+&#]/);
    expect(decodeURIComponent(query)).toBe("/x/a+b&c#d.wav");
  });

  it("carries a Windows path", () => {
    const url = mediaServerUrl(BASE, "C:\\Users\\me\\previews\\mix.wav");
    expect(decodeURIComponent(url.split("?p=")[1])).toBe("C:\\Users\\me\\previews\\mix.wav");
  });
});
