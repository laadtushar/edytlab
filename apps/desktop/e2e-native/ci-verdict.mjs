// The CI verdict on a native run (#1345). suite.mjs exits 0 whatever its
// stories did, because a recording run wants every story tried and the
// report written. CI needs a red when a story it asked for did not pass, so
// this reads the run's results.json afterwards:
//
//   node ci-verdict.mjs <results.json> <story-id> [<story-id> ...]
//
// Exits 1 when any named story is missing from the results (a renamed story
// would otherwise match nothing and pass by running nothing) or did not pass,
// including "blocked": the CI stories talk to no paid model, so a usage limit
// there is a fault too.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** The ids in `wanted` that did not pass in `results` (suite.mjs's
 * results.json), each with why: its status, or "did not run". */
export function failures(results, wanted) {
  const byId = new Map(results.map((r) => [r.id, r]));
  return wanted
    .map((id) => ({ id, status: byId.get(id)?.status ?? "did not run", error: byId.get(id)?.error }))
    .filter((r) => r.status !== "pass");
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [file, ...wanted] = process.argv.slice(2);
  if (!file || wanted.length === 0) {
    console.error("usage: node ci-verdict.mjs <results.json> <story-id> [<story-id> ...]");
    process.exit(64);
  }
  const bad = failures(JSON.parse(readFileSync(file, "utf8")), wanted);
  for (const r of bad) console.error(`::error::${r.id}: ${r.status}${r.error ? ` (${r.error.split("\n")[0]})` : ""}`);
  console.log(`${wanted.length - bad.length}/${wanted.length} native stories passed`);
  process.exit(bad.length ? 1 : 0);
}
