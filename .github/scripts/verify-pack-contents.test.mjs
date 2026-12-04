// Tests for verify-pack-contents.mjs, the release-time gate that asserts every
// file declared in a packed tarball's `files` whitelist is actually present in
// the tarball. Regression coverage for #944 (2.76.0 shipped @fallow-cli/*
// platform packages without their `.sig` siblings).
//
// Run: node --test .github/scripts/verify-pack-contents.test.mjs

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { verifyTarball } from "./verify-pack-contents.mjs";

// Build a .tgz whose internal layout matches `npm pack` output: every path is
// under a top-level `package/` directory. `files` is the declared whitelist
// written into package.json; `present` is the set of files actually staged on
// disk before packing (the gap between the two is what the gate must catch).
function makeTarball({ files, present }) {
  const work = mkdtempSync(join(tmpdir(), "verify-pack-"));
  const pkgDir = join(work, "package");
  mkdirSync(pkgDir, { recursive: true });
  writeFileSync(
    join(pkgDir, "package.json"),
    JSON.stringify({ name: "@fallow-cli/test-platform", version: "9.9.9", files }, null, 2),
  );
  for (const rel of present) {
    const full = join(pkgDir, rel);
    mkdirSync(join(full, ".."), { recursive: true });
    writeFileSync(full, `stub:${rel}`);
  }
  const tgz = join(work, "pkg.tgz");
  // -C work so the archive root is `package/...`, matching npm pack.
  execFileSync("tar", ["-czf", tgz, "-C", work, "package"]);
  return { tgz, cleanup: () => rmSync(work, { recursive: true, force: true }) };
}

test("passes when every declared file is present", () => {
  const files = [
    "fallow",
    "fallow.sig",
    "fallow.mldsa65.sig",
    "fallow-lsp",
    "fallow-lsp.sig",
    "fallow-lsp.mldsa65.sig",
  ];
  const { tgz, cleanup } = makeTarball({ files, present: files });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, true);
    assert.deepEqual(result.missing, []);
    assert.equal(result.checked.length, 6);
  } finally {
    cleanup();
  }
});

test("fails and names the missing .sig when a declared signature is absent", () => {
  // Reproduces the 2.76.0 shape: binaries staged, .sig siblings missing.
  const files = ["fallow", "fallow.sig", "fallow-lsp", "fallow-lsp.sig"];
  const present = ["fallow", "fallow-lsp"]; // both .sig files absent
  const { tgz, cleanup } = makeTarball({ files, present });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, false);
    assert.deepEqual(result.missing.toSorted(), ["fallow-lsp.sig", "fallow.sig"]);
  } finally {
    cleanup();
  }
});

test("skips glob and negation entries (npm globs may match nothing)", () => {
  const files = ["fallow", "fallow.sig", "fallow.mldsa65.sig", "skills/**", "!skills/_artifacts"];
  const present = ["fallow", "fallow.sig", "fallow.mldsa65.sig"]; // no skills/ dir on disk
  const { tgz, cleanup } = makeTarball({ files, present });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, true);
    assert.deepEqual(result.missing, []);
    assert.deepEqual(result.skipped.toSorted(), ["!skills/_artifacts", "skills/**"]);
  } finally {
    cleanup();
  }
});

test("treats a declared directory as present when its contents are packed", () => {
  const files = ["bin", "fallow.sig"];
  const present = ["bin/fallow", "fallow.sig"]; // `bin` is a dir, only its child is packed
  const { tgz, cleanup } = makeTarball({ files, present });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, true);
    assert.deepEqual(result.missing, []);
  } finally {
    cleanup();
  }
});

// Build a tarball with an explicit package name so the signed-binary invariant
// (which keys on `@fallow-cli/<platform>` names) can be exercised.
function makeNamedTarball({ name, files, present, fallowDigests }) {
  const work = mkdtempSync(join(tmpdir(), "verify-pack-"));
  const pkgDir = join(work, "package");
  mkdirSync(pkgDir, { recursive: true });
  writeFileSync(
    join(pkgDir, "package.json"),
    JSON.stringify({ name, version: "9.9.9", files, fallowDigests }, null, 2),
  );
  for (const rel of present) {
    writeFileSync(join(pkgDir, rel), `stub:${rel}`);
  }
  const tgz = join(work, "pkg.tgz");
  execFileSync("tar", ["-czf", tgz, "-C", work, "package"]);
  return { tgz, cleanup: () => rmSync(work, { recursive: true, force: true }) };
}

const SIMILAR_CODE_BINARY = "fallow-similar-code";
const SIMILAR_CODE_FILES = [
  SIMILAR_CODE_BINARY,
  `${SIMILAR_CODE_BINARY}.sig`,
  `${SIMILAR_CODE_BINARY}.mldsa65.sig`,
];
const SIMILAR_CODE_BYTES = `stub:${SIMILAR_CODE_BINARY}`;
const SIMILAR_CODE_DIGEST = `sha256:${createHash("sha256")
  .update(SIMILAR_CODE_BYTES)
  .digest("hex")}`;

test("passes a similar-code platform package with its exact embedded binary digest", () => {
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/fallow-similar-code-linux-x64-gnu",
    files: SIMILAR_CODE_FILES,
    present: SIMILAR_CODE_FILES,
    fallowDigests: { [SIMILAR_CODE_BINARY]: SIMILAR_CODE_DIGEST },
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, true);
    assert.deepEqual(result.digestErrors, []);
  } finally {
    cleanup();
  }
});

test("fails a similar-code platform package without an embedded binary digest", () => {
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/fallow-similar-code-linux-x64-gnu",
    files: SIMILAR_CODE_FILES,
    present: SIMILAR_CODE_FILES,
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, false);
    assert.deepEqual(result.digestErrors, [
      "package.json must contain exactly one fallowDigests entry for fallow-similar-code",
    ]);
  } finally {
    cleanup();
  }
});

test("fails a similar-code platform package with a malformed embedded binary digest", () => {
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/fallow-similar-code-linux-x64-gnu",
    files: SIMILAR_CODE_FILES,
    present: SIMILAR_CODE_FILES,
    fallowDigests: { [SIMILAR_CODE_BINARY]: "sha256:ABC" },
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, false);
    assert.deepEqual(result.digestErrors, [
      "fallowDigests.fallow-similar-code must match sha256:<64 lowercase hex>",
    ]);
  } finally {
    cleanup();
  }
});

test("fails a similar-code platform package whose embedded digest mismatches the binary", () => {
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/fallow-similar-code-linux-x64-gnu",
    files: SIMILAR_CODE_FILES,
    present: SIMILAR_CODE_FILES,
    fallowDigests: { [SIMILAR_CODE_BINARY]: `sha256:${"0".repeat(64)}` },
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, false);
    assert.deepEqual(result.digestErrors, [
      "fallowDigests.fallow-similar-code does not match the packaged binary",
    ]);
  } finally {
    cleanup();
  }
});

const SIGNED_PLATFORM_FILES = [
  "fallow",
  "fallow.sig",
  "fallow.mldsa65.sig",
  "fallow-lsp",
  "fallow-lsp.sig",
  "fallow-lsp.mldsa65.sig",
  "fallow-mcp",
  "fallow-mcp.sig",
  "fallow-mcp.mldsa65.sig",
];

test("fails a CLI platform package whose binary lost its .sig from both files and disk", () => {
  // The future-regression shape: `files` no longer declares the sigs AND the
  // sigs are absent on disk. The declared-files check passes (self-consistent),
  // but the every-binary-is-signed invariant must still fail.
  const files = ["fallow", "fallow-lsp", "fallow-mcp"]; // no .sig declared
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/linux-x64-gnu",
    files,
    present: files, // no .sig on disk either
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, false);
    assert.deepEqual(result.missing, []); // declared-files check is satisfied
    assert.deepEqual(result.missingSignatures.toSorted(), [
      "fallow-lsp.mldsa65.sig",
      "fallow-lsp.sig",
      "fallow-mcp.mldsa65.sig",
      "fallow-mcp.sig",
      "fallow.mldsa65.sig",
      "fallow.sig",
    ]);
  } finally {
    cleanup();
  }
});

test("passes a fully-signed CLI platform package", () => {
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/linux-x64-gnu",
    files: SIGNED_PLATFORM_FILES,
    present: [...SIGNED_PLATFORM_FILES, "README.md"],
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, true);
    assert.deepEqual(result.missingSignatures, []);
  } finally {
    cleanup();
  }
});

test("passes a single-binary (multicall) CLI platform package", () => {
  // The shipping shape since the multicall change: platform packages carry one
  // signed `fallow` binary; the bundled lsp/mcp launchers live in the wrapper.
  const files = ["fallow", "fallow.sig", "fallow.mldsa65.sig"];
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/linux-x64-gnu",
    files,
    present: [...files, "README.md"],
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, true);
    assert.deepEqual(result.missing, []);
    assert.deepEqual(result.missingSignatures, []);
  } finally {
    cleanup();
  }
});

test("requires .exe.sig siblings on win32 platform packages", () => {
  const files = ["fallow.exe", "fallow-lsp.exe", "fallow-mcp.exe"]; // sigs dropped
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/win32-x64-msvc",
    files,
    present: files,
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, false);
    assert.deepEqual(result.missingSignatures.toSorted(), [
      "fallow-lsp.exe.mldsa65.sig",
      "fallow-lsp.exe.sig",
      "fallow-mcp.exe.mldsa65.sig",
      "fallow-mcp.exe.sig",
      "fallow.exe.mldsa65.sig",
      "fallow.exe.sig",
    ]);
  } finally {
    cleanup();
  }
});

test("fails a CLI platform package whose binary has no ML-DSA-65 signature", () => {
  const files = ["fallow", "fallow.sig"];
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/linux-x64-gnu",
    files,
    present: files,
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, false);
    assert.deepEqual(result.missing, []);
    assert.deepEqual(result.missingSignatures, ["fallow.mldsa65.sig"]);
  } finally {
    cleanup();
  }
});

test("fails a similar-code platform package without an ML-DSA-65 signature", () => {
  const files = [SIMILAR_CODE_BINARY, `${SIMILAR_CODE_BINARY}.sig`];
  const { tgz, cleanup } = makeNamedTarball({
    name: "@fallow-cli/fallow-similar-code-linux-x64-gnu",
    files,
    present: files,
    fallowDigests: { [SIMILAR_CODE_BINARY]: SIMILAR_CODE_DIGEST },
  });
  try {
    const result = verifyTarball(tgz);
    assert.equal(result.ok, false);
    assert.deepEqual(result.missingSignatures, [`${SIMILAR_CODE_BINARY}.mldsa65.sig`]);
  } finally {
    cleanup();
  }
});

test("does not require signatures on the fallow wrapper or NAPI packages", () => {
  // The `fallow` wrapper ships unsigned JS/dirs; NAPI packages ship .node addons.
  const wrapper = makeNamedTarball({
    name: "fallow",
    files: ["bin", "scripts", "README.md"],
    present: ["bin", "scripts", "README.md"],
  });
  const napi = makeNamedTarball({
    name: "@fallow-cli/fallow-node-linux-x64-gnu",
    files: ["fallow-node.linux-x64-gnu.node", "README.md"],
    present: ["fallow-node.linux-x64-gnu.node", "README.md"],
  });
  try {
    assert.equal(verifyTarball(wrapper.tgz).ok, true);
    assert.equal(verifyTarball(napi.tgz).ok, true);
  } finally {
    wrapper.cleanup();
    napi.cleanup();
  }
});

test("the release workflow command verifies a tarball", () => {
  const files = ["fallow", "fallow.sig", "fallow.mldsa65.sig"];
  const { tgz, cleanup } = makeTarball({ files, present: files });
  try {
    const script = fileURLToPath(new URL("./verify-pack-contents.mjs", import.meta.url));
    const result = spawnSync(process.execPath, [script, tgz], {
      cwd: fileURLToPath(new URL("../..", import.meta.url)),
      encoding: "utf8",
    });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, "OK @fallow-cli/test-platform@9.9.9: 3 declared file(s) present\n");
  } finally {
    cleanup();
  }
});
