import { afterEach, describe, expect, it, vi } from "vitest";

describe("single-key shortcuts switch (#1456)", () => {
  afterEach(() => {
    localStorage.clear();
    vi.restoreAllMocks();
    vi.resetModules();
  });

  const load = () => import("../singleKeyShortcuts");

  it("is on by default", async () => {
    const mod = await load();
    expect(mod.singleKeyShortcutsOn()).toBe(true);
  });

  it("is kept off across a reload of the app", async () => {
    (await load()).setSingleKeyShortcutsOn(false);
    vi.resetModules();
    expect((await load()).singleKeyShortcutsOn()).toBe(false);
  });

  it("turned back on, leaves nothing stored", async () => {
    const mod = await load();
    mod.setSingleKeyShortcutsOn(false);
    mod.setSingleKeyShortcutsOn(true);
    expect(mod.singleKeyShortcutsOn()).toBe(true);
    expect(localStorage.length).toBe(0);
  });

  it("holds the choice for this session when storage refuses it", async () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("quota");
    });
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    const mod = await load();
    expect(mod.singleKeyShortcutsOn()).toBe(true);
    mod.setSingleKeyShortcutsOn(false);
    expect(mod.singleKeyShortcutsOn()).toBe(false);
  });

  it("counts one printable character with no Ctrl, Cmd or Alt", async () => {
    const { isCharacterKey } = await load();
    const k = (key: string, mods: Partial<KeyboardEvent> = {}) =>
      isCharacterKey({ key, ctrlKey: false, metaKey: false, altKey: false, ...mods });
    expect(k("l")).toBe(true);
    expect(k("?")).toBe(true);
    expect(k("0")).toBe(true);
    expect(k(" ")).toBe(false);
    expect(k("ArrowLeft")).toBe(false);
    expect(k("Escape")).toBe(false);
    expect(k("z", { ctrlKey: true })).toBe(false);
    expect(k("k", { metaKey: true })).toBe(false);
    expect(k("l", { altKey: true })).toBe(false);
  });
});
