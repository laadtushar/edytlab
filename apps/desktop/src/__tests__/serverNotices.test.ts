// @vitest-environment node
/** The page-wide notices and what a caller still shows (#1374 follow-up). */

import { describe, expect, it } from "vitest";

import { createNoticeChannel, droppedWork, failureToShow, isDroppedWork } from "../lib/serverNotices";

// A render refused for the day was shown twice: in the notice above the app
// and again in the caller's red banner.
describe("failureToShow", () => {
  const daily = (message: string) => ({ kind: "dailyLimit" as const, message, limit: "render", resetsAt: null });

  it("is null for the refusal the daily-limit notice says now, and the text otherwise", () => {
    const notices = createNoticeChannel();
    expect(failureToShow("render limit reached for today", notices)).toBe("render limit reached for today");
    notices.report(daily("render limit reached for today"));
    expect(failureToShow("render limit reached for today", notices)).toBeNull();
    expect(failureToShow("the render failed: bad file", notices)).toBe("the render failed: bad file");
  });

  it("shows it again once the notice is closed or replaced", () => {
    const notices = createNoticeChannel();
    notices.report(daily("render limit reached for today"));
    notices.dismissed();
    expect(failureToShow("render limit reached for today", notices)).toBe("render limit reached for today");
    notices.report(daily("render limit reached for today"));
    notices.report({ kind: "rate", message: "too many requests", retryAfterSeconds: 1 });
    expect(failureToShow("render limit reached for today", notices)).toBe("render limit reached for today");
    notices.report(daily("render limit reached for today"));
    notices.report({ kind: "accountCheck" });
    expect(failureToShow("render limit reached for today", notices)).toBeNull();
  });
});

// A read the page dropped when it left a project rejects with an
// AbortError; a caller that shows failures must not show that one.
describe("the page's own dropped work", () => {
  it("is not shown, while any other abort still is", () => {
    const notices = createNoticeChannel();
    const ours = droppedWork("the project or the sign-in changed, so this read was not sent");
    expect(ours.name).toBe("AbortError");
    expect(isDroppedWork(ours)).toBe(true);
    expect(failureToShow(ours, notices)).toBeNull();
    const other = new DOMException("The user aborted a request.", "AbortError");
    expect(isDroppedWork(other)).toBe(false);
    expect(failureToShow(other, notices)).toBe(String(other));
    expect(isDroppedWork("the project or the sign-in changed, so this read was not sent")).toBe(false);
  });
});

describe("a full server's notice", () => {
  it("ends with the next answered command, once, and only after a full notice", () => {
    const notices = createNoticeChannel();
    const heard: string[] = [];
    notices.subscribe((n) => heard.push(n.kind));
    notices.answered();
    expect(heard).toEqual([]);
    notices.report({ kind: "serverFull", retryAfterSeconds: 60 });
    notices.answered();
    notices.answered();
    expect(heard).toEqual(["serverFull", "room"]);
    // A later notice replaces the full one above the app: an answer then says nothing.
    notices.report({ kind: "serverFull", retryAfterSeconds: 60 });
    notices.report({ kind: "storageFull", message: "full disk" });
    notices.answered();
    expect(heard).toEqual(["serverFull", "room", "serverFull", "storageFull"]);
    // Closed by the person: nothing left to end.
    notices.report({ kind: "serverFull", retryAfterSeconds: null });
    notices.dismissed();
    notices.answered();
    expect(heard[heard.length - 1]).toBe("serverFull");
  });
});
