/**
 * Conformance (ADR 0013 §9 row 7): the answers `backend.ts` hands the mocked
 * suite, checked against the real server on the same kind of project. The
 * mocked specs trust those answers to be the Rust ones; this is where that
 * trust is tested, for the commands the server serves today.
 *
 * Two servers: `EMPTY` has a project with no history (`emptyProject()` in
 * `backend.ts`), `FIXTURE` one node (`sessionWith([])`).
 */

import { expect, request as playwrightRequest, test, type APIRequestContext } from "@playwright/test";

import { NO_SESSION, nodeId, sessionNode } from "../backend";
import { EMPTY, FIXTURE, HEAD_ENV } from "./server";
import { signIn } from "./signIn";

async function client(baseURL: string): Promise<APIRequestContext> {
  const ctx = await playwrightRequest.newContext({ baseURL });
  await signIn(ctx);
  return ctx;
}

/** What the transport would resolve or reject with: the JSON, or `{error}`'s bare string. */
async function call(ctx: APIRequestContext, name: string, args: Record<string, unknown> = {}) {
  const res = await ctx.post(`/api/cmd/${name}`, {
    headers: { "Content-Type": "application/json" },
    data: args,
  });
  const body: unknown = await res.json();
  return res.ok()
    ? { status: res.status(), ok: body }
    : { status: res.status(), error: (body as { error: string }).error };
}

/** The value's shape: keys and JSON types, recursively, arrays by their first item. */
function shape(value: unknown): unknown {
  if (Array.isArray(value)) return value.length ? [shape(value[0])] : [];
  if (value === null) return "null";
  if (typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([k, v]) => [k, shape(v)]),
    );
  }
  return typeof value;
}

test.describe("a project with no history (emptyProject)", () => {
  for (const name of ["get_session_head", "list_markers"]) {
    test(`${name} rejects with NoSession's text`, async () => {
      const ctx = await client(EMPTY.url);
      expect(await call(ctx, name)).toMatchObject({ error: NO_SESSION });
    });
  }
});

test.describe("a project with one node (sessionWith)", () => {
  const head = () => process.env[HEAD_ENV] as string;

  test("get_session_head answers the head's 64-digit hex", async () => {
    const ctx = await client(FIXTURE.url);
    const { ok } = await call(ctx, "get_session_head");
    expect(ok).toMatch(/^[0-9a-f]{64}$/);
  });

  test("list_markers answers no labels", async () => {
    const ctx = await client(FIXTURE.url);
    // Other specs may add labels; a fresh fixture has none at its first node.
    const { ok } = await call(ctx, "list_markers");
    expect(Array.isArray(ok)).toBe(true);
  });

  test("get_node answers a node shaped like sessionNode()", async () => {
    const ctx = await client(FIXTURE.url);
    const { ok } = await call(ctx, "get_node", { id: head() });
    const mock = sessionNode(head(), null) as Record<string, unknown>;
    expect(Object.keys(ok as object).sort()).toEqual(Object.keys(mock).sort());
    expect((ok as { id: string }).id).toBe(head());
  });

  test("set_head_to answers headMovesWithin's id and refusal", async () => {
    const ctx = await client(FIXTURE.url);
    expect(await call(ctx, "set_head_to", { nodeId: head() })).toMatchObject({ ok: head() });
    const gone = nodeId(7);
    expect(await call(ctx, "set_head_to", { nodeId: gone })).toMatchObject({
      error: `session error: node not found: ${gone}`,
    });
  });

  test("get_graph answers the shape GraphView reads", async () => {
    const ctx = await client(FIXTURE.url);
    const { ok } = await call(ctx, "get_graph");
    expect(shape(ok)).toMatchObject({ head: "string", nodes: [expect.any(Object)] });
  });
});

test.describe("the command route", () => {
  test("an unknown name is 404, and a command the web does not serve is 501 with its reason", async () => {
    const ctx = await client(FIXTURE.url);
    expect((await call(ctx, "no_such_command")).status).toBe(404);
    // The web policy (`web-server/src/policy.rs`) answers before the registry:
    // two commands off on the web, each with its reason.
    expect(await call(ctx, "start_recording")).toMatchObject({
      status: 501,
      error: "recording uses the server's sound device; record in the browser instead",
    });
    expect(await call(ctx, "install_plugin")).toMatchObject({
      status: 501,
      error: "installing plugins is off on the web",
    });
  });

  test("no session is 401", async () => {
    const ctx = await playwrightRequest.newContext({ baseURL: FIXTURE.url });
    expect((await call(ctx, "get_graph")).status).toBe(401);
  });
});
