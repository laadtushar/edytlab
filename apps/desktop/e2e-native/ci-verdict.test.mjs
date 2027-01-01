// The CI verdict on a native run (no display, driver or app needed):
//
//   node --test apps/desktop/e2e-native/ci-verdict.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { failures } from "./ci-verdict.mjs";

test("every named story passed: no failures", () => {
  const results = [
    { id: "4-playback-keys", status: "pass" },
    { id: "3-new-project", status: "pass" },
  ];
  assert.deepEqual(failures(results, ["4-playback-keys", "3-new-project"]), []);
});

test("a failed story is returned with its status and full error", () => {
  const results = [{ id: "4-playback-keys", status: "fail", error: "status said load failed\nat step 3" }];
  assert.deepEqual(failures(results, ["4-playback-keys"]), [
    { id: "4-playback-keys", status: "fail", error: "status said load failed\nat step 3" },
  ]);
});

test("a story that never ran fails, so a renamed id cannot pass by matching nothing", () => {
  assert.deepEqual(failures([{ id: "other", status: "pass" }], ["4-playback-keys"]), [
    { id: "4-playback-keys", status: "did not run", error: undefined },
  ]);
});

test("blocked counts as a failure", () => {
  assert.equal(failures([{ id: "3-new-project", status: "blocked" }], ["3-new-project"]).length, 1);
});
