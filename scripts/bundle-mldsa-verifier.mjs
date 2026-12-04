#!/usr/bin/env node
/**
 * Bundle the pure JavaScript ML-DSA-65 verifier that the npm wrappers and the
 * GitHub Action load when `node:crypto` cannot verify ML-DSA-65 (Node.js 22).
 *
 * The wrappers have no install step that could fetch a dependency, and the
 * Action runs the wrapper scripts from its own checkout. So the verifier is a
 * committed, self-contained CommonJS file next to each verifier script. The
 * source is `@noble/post-quantum` at the exact version in the root
 * `package.json`, the same library and version as the VS Code extension.
 *
 * Before the script writes or accepts a bundle, the bundle and the source
 * package must both accept the release-signing test vector and refuse a
 * changed copy of it.
 *
 * Usage:
 *   node scripts/bundle-mldsa-verifier.mjs          write the bundles
 *   node scripts/bundle-mldsa-verifier.mjs --check  fail when a bundle is stale
 */

import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { ml_dsa65 as sourceMlDsa65 } from "@noble/post-quantum/ml-dsa.js";
import { rolldown } from "rolldown";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SOURCE_PACKAGE = "@noble/post-quantum";
const VECTOR_PATH = "tests/fixtures/release-signing/mldsa65-node-vector.json";

const BUNDLE_TARGETS = [
  "npm/fallow/scripts/vendor/ml-dsa65.bundle.js",
  "npm/fallow-similar-code/scripts/vendor/ml-dsa65.bundle.js",
];

const require = createRequire(import.meta.url);

// The package exports no `./package.json`, so resolve its root module. That
// module sits at the top of the package folder.
const sourcePackageDir = () =>
  dirname(require.resolve(`${SOURCE_PACKAGE}/ml-dsa.js`, { paths: [REPO_ROOT] }));

// The VS Code extension bundles the same library. Both pins must agree, so
// every verifier runs the same ML-DSA-65 code.
const pinnedVersion = () => {
  const readPin = (manifest, field) =>
    JSON.parse(readFileSync(join(REPO_ROOT, manifest), "utf8"))[field]?.[SOURCE_PACKAGE];
  const root = readPin("package.json", "devDependencies");
  const extension = readPin("editors/vscode/package.json", "dependencies");
  if (root !== extension) {
    throw new Error(
      `package.json pins ${SOURCE_PACKAGE} ${root}, but editors/vscode/package.json pins ${extension}. Pin the same version in both.`,
    );
  }
  return root;
};

const header = (version, license) =>
  [
    "// GENERATED FILE. Do not edit by hand.",
    `// Source: ${SOURCE_PACKAGE}@${version}, bundled by scripts/bundle-mldsa-verifier.mjs.`,
    "// Regenerate: node scripts/bundle-mldsa-verifier.mjs",
    "//",
    ...license.split("\n").map((line) => (line ? `// ${line}` : "//")),
    "",
  ].join("\n");

const buildBundle = async () => {
  const packageDir = sourcePackageDir();
  const manifest = JSON.parse(readFileSync(join(packageDir, "package.json"), "utf8"));
  const pinned = pinnedVersion();
  if (manifest.version !== pinned) {
    throw new Error(
      `${SOURCE_PACKAGE} ${manifest.version} is installed, but package.json pins ${pinned}. Run pnpm install.`,
    );
  }
  const license = readFileSync(join(packageDir, "LICENSE"), "utf8").trim();
  const scratch = mkdtempSync(join(tmpdir(), "fallow-mldsa-bundle-"));
  try {
    const entry = join(scratch, "entry.mjs");
    writeFileSync(
      entry,
      `export { ml_dsa65 } from ${JSON.stringify(`${SOURCE_PACKAGE}/ml-dsa.js`)};\n`,
    );
    const bundle = await rolldown({
      input: entry,
      platform: "node",
      cwd: REPO_ROOT,
      resolve: { modules: [join(REPO_ROOT, "node_modules")] },
    });
    const { output } = await bundle.generate({ format: "cjs", minify: false });
    await bundle.close();
    return `${header(manifest.version, license)}${output[0].code}`;
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
};

const loadBundle = (code) => {
  const scratch = mkdtempSync(join(tmpdir(), "fallow-mldsa-bundle-"));
  try {
    const path = join(scratch, "ml-dsa65.bundle.cjs");
    writeFileSync(path, code);
    return createRequire(path)(path).ml_dsa65;
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
};

const assertVectorAgreement = (bundled) => {
  const vector = JSON.parse(readFileSync(join(REPO_ROOT, VECTOR_PATH), "utf8"));
  const message = new TextEncoder().encode(vector.message_utf8);
  const publicKey = Uint8Array.from(Buffer.from(vector.public_key_hex, "hex"));
  const signature = Uint8Array.from(Buffer.from(vector.signature_hex, "hex"));
  const changed = Uint8Array.from(signature);
  changed[0] ^= 1;
  for (const [name, verifier] of [
    ["source", sourceMlDsa65],
    ["bundle", bundled],
  ]) {
    if (!verifier.verify(signature, message, publicKey)) {
      throw new Error(`The ${name} verifier refused the signature in ${VECTOR_PATH}.`);
    }
    if (verifier.verify(changed, message, publicKey)) {
      throw new Error(`The ${name} verifier accepted a changed signature from ${VECTOR_PATH}.`);
    }
  }
};

const readCurrent = (path) => {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return null;
  }
};

const parseArgs = (args) => {
  if (args.length === 0) return { check: false };
  if (args.length === 1 && args[0] === "--check") return { check: true };
  throw new Error(`Unknown arguments: ${args.join(" ")}. Use no argument or --check.`);
};

const main = async () => {
  const { check } = parseArgs(process.argv.slice(2));
  const code = await buildBundle();
  assertVectorAgreement(loadBundle(code));
  const stale = [];
  for (const target of BUNDLE_TARGETS) {
    const path = join(REPO_ROOT, target);
    if (readCurrent(path) === code) continue;
    if (check) {
      stale.push(target);
    } else {
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, code);
      console.log(`wrote ${target}`);
    }
  }
  if (stale.length > 0) {
    console.error(
      `Stale ML-DSA-65 verifier bundle: ${stale.join(", ")}. Run node scripts/bundle-mldsa-verifier.mjs.`,
    );
    process.exitCode = 1;
  }
};

await main();
