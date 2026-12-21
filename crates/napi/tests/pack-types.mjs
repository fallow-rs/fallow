// Packs a fresh copy of crates/napi without pre-generated output-contract.d.ts
// and verifies that prepack bundles types/output-contract.d.ts in the tarball.
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const napiRoot = dirname(dirname(fileURLToPath(import.meta.url)));
const repoRoot = dirname(dirname(napiRoot));
const scratch = mkdtempSync(join(tmpdir(), "fallow-napi-pack-"));

try {
  const stagedNapi = join(scratch, "crates", "napi");
  const stagedOutDir = join(scratch, "pack-out");
  const stagedContractDir = join(scratch, "npm", "fallow", "types");
  mkdirSync(join(stagedNapi, "types"), { recursive: true });
  mkdirSync(stagedOutDir, { recursive: true });
  mkdirSync(stagedContractDir, { recursive: true });

  for (const file of [
    "package.json",
    "index.js",
    "loader.js",
    "loader.mjs",
    "type-aware-command.js",
    "index.d.ts",
    "README.md",
  ]) {
    cpSync(join(napiRoot, file), join(stagedNapi, file));
  }
  cpSync(join(napiRoot, "scripts"), join(stagedNapi, "scripts"), { recursive: true });
  cpSync(join(napiRoot, "types", "index.d.ts"), join(stagedNapi, "types", "index.d.ts"));
  cpSync(
    join(repoRoot, "npm", "fallow", "types", "output-contract.d.ts"),
    join(stagedContractDir, "output-contract.d.ts"),
  );

  assert.equal(
    existsSync(join(stagedNapi, "types", "output-contract.d.ts")),
    false,
    "fresh copy must not contain pre-generated types/output-contract.d.ts",
  );

  const npmCmd = process.platform === "win32" ? "npm.cmd" : "npm";
  const stdout = execFileSync(
    npmCmd,
    ["pack", "--ignore-scripts=false", "--json", "--pack-destination", stagedOutDir],
    {
      cwd: stagedNapi,
      encoding: "utf8",
      shell: process.platform === "win32",
    },
  );

  const jsonMatch = stdout.match(/^[{[]/m);
  assert.ok(
    jsonMatch && jsonMatch.index !== undefined,
    `unexpected npm pack --json output:\n${stdout}`,
  );
  const parsed = JSON.parse(stdout.slice(jsonMatch.index));
  const packResult = Array.isArray(parsed) ? parsed[0] : Object.values(parsed)[0];
  assert.ok(
    packResult && Array.isArray(packResult.files),
    `unexpected npm pack --json output:\n${stdout}`,
  );
  const packedPaths = new Set(packResult.files.map((entry) => entry.path));

  assert.ok(packedPaths.has("index.d.ts"), "tarball must include index.d.ts");
  assert.ok(packedPaths.has("types/index.d.ts"), "tarball must include types/index.d.ts");
  assert.ok(
    packedPaths.has("types/output-contract.d.ts"),
    "tarball must include types/output-contract.d.ts via prepack",
  );
  assert.ok(
    existsSync(join(stagedOutDir, packResult.filename)),
    "tarball file must exist in pack destination",
  );

  console.log("  [PASS] npm pack bundles types/output-contract.d.ts via prepack");
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
