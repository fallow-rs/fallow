import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";

// The sync API of the backend needs Node internals that Bun does not provide,
// so the sidecar must stop under Bun with a message that names the runtime
// (fallow-rs/fallow#6343).
//
// The test needs `bun` on PATH. Without it the test is skipped, unless
// `FALLOW_REQUIRE_BUN=1` is set. A CI job that installs Bun sets it.
const hasBun = spawnSync("bun", ["--version"], { encoding: "utf8" }).status === 0;
if (!hasBun && process.env.FALLOW_REQUIRE_BUN === "1") {
  throw new Error("FALLOW_REQUIRE_BUN=1 is set, but bun is not on PATH");
}

const sidecar = fileURLToPath(new URL("../fallow-type-aware.mjs", import.meta.url));

test("the sidecar names Bun as the cause under Bun", { skip: !hasBun }, () => {
  const result = spawnSync("bun", [sidecar, "--status"], { encoding: "utf8", input: "" });
  assert.equal(result.status, 2, result.stderr);
  assert.match(
    result.stderr,
    /^fallow-type-aware: the TypeScript API needs Node\.js 20 or later, but this process runs under Bun \d/u,
  );
});
