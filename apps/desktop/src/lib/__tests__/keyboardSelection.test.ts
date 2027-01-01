import { describe, expect, it } from "vitest";

import { selectionWithEnd, selectionWithStart } from "../keyboardSelection";

describe("I sets the selection's start at the playhead (#1456)", () => {
  it("runs to the end of the session when nothing is selected", () => {
    expect(selectionWithStart(null, 2, 10)).toEqual({ start: 2, end: 10 });
  });
  it("keeps an end that is still after the new start", () => {
    expect(selectionWithStart({ start: 1, end: 6 }, 3, 10)).toEqual({ start: 3, end: 6 });
  });
  it("runs to the end of the session when the old end is before the new start", () => {
    expect(selectionWithStart({ start: 1, end: 4 }, 5, 10)).toEqual({ start: 5, end: 10 });
  });
  it("makes no selection of no length, at the very end", () => {
    expect(selectionWithStart(null, 10, 10)).toBeNull();
  });
  it("makes nothing from a time that is not a number", () => {
    expect(selectionWithStart(null, Number.NaN, 10)).toBeNull();
    expect(selectionWithStart(null, 1, Number.POSITIVE_INFINITY)).toBeNull();
  });
});

describe("O sets the selection's end at the playhead (#1456)", () => {
  it("runs from zero when nothing is selected", () => {
    expect(selectionWithEnd(null, 4)).toEqual({ start: 0, end: 4 });
  });
  it("keeps a start that is still before the new end", () => {
    expect(selectionWithEnd({ start: 2, end: 8 }, 5)).toEqual({ start: 2, end: 5 });
  });
  it("runs from zero when the old start is after the new end", () => {
    expect(selectionWithEnd({ start: 6, end: 8 }, 3)).toEqual({ start: 0, end: 3 });
  });
  it("makes no selection of no length, at zero", () => {
    expect(selectionWithEnd(null, 0)).toBeNull();
  });
});
