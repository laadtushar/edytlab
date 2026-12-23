import { afterEach, describe, expect, it } from "vitest";

import { styleNonce } from "../styleNonce";

describe("styleNonce", () => {
  afterEach(() => {
    document.head.querySelectorAll('meta[name="csp-nonce"]').forEach((m) => m.remove());
  });

  it("is undefined on a page the server did not send (desktop, vite)", () => {
    expect(styleNonce()).toBeUndefined();
  });

  it("reads the nonce the server put in the page", () => {
    const meta = document.createElement("meta");
    meta.name = "csp-nonce";
    meta.content = "abc123";
    document.head.appendChild(meta);
    expect(styleNonce()).toBe("abc123");
  });
});
