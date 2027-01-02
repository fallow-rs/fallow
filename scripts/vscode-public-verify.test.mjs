import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  backendExecutableMode,
  getVsixVariant,
  TYPE_AWARE_SIDECAR_FILES,
} from "../editors/vscode/scripts/vsix-targets.mjs";
import {
  EXPECTED_TARGETS,
  computePayload,
  downloadToFile,
  extractVsix,
  fetchHttpsBounded,
  fetchJson,
  marketplaceDownloads,
  openVsxDownload,
  openVsxMetadataUrl,
  parseChecksums,
  retry,
  validateInventory,
  verifyExtractedPayload,
} from "./vscode-public-verify.mjs";

const VERSION = "3.17.0";
const FIXTURE_ROOT = "scripts/fixtures/vscode-public-verify";

const loadMarketplace = () =>
  JSON.parse(readFileSync(join(FIXTURE_ROOT, "marketplace.json"), "utf8"));

const entryFor = (target) => {
  const variant = getVsixVariant(target);
  return {
    file: `fallow-vscode-${VERSION}-${target}.vsix`,
    target,
    targetPlatform: target === "universal" ? null : target,
    version: VERSION,
    bytes: 100,
    sha256: "1".repeat(64),
    payload: { fileCount: 2, sha256: "2".repeat(64) },
    typescriptVersion: "7.0.0-dev.20260815.1",
    backends: variant.backends.map((backend) => ({
      package: backend.packageName,
      os: backend.os,
      cpu: backend.cpu,
      executable: `dist/type-aware/node_modules/${backend.packageName}/lib/${backend.executable}`,
      bytes: 10,
      sha256: "3".repeat(64),
      mode: backendExecutableMode(backend),
    })),
    sidecar: TYPE_AWARE_SIDECAR_FILES.map(({ path, mode }) => ({
      path,
      bytes: 10,
      sha256: "4".repeat(64),
      mode,
    })),
  };
};

const writeModeRecords = (extension, entry) => {
  for (const record of [
    ...entry.backends.map(({ executable, mode }) => ({ path: executable, mode })),
    ...entry.sidecar,
  ]) {
    const path = join(extension, record.path);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, record.path);
    chmodSync(path, record.mode);
  }
};

const validInventory = () => ({
  schemaVersion: 1,
  extensionVersion: VERSION,
  entries: EXPECTED_TARGETS.map(entryFor),
});

const withTemporaryDirectory = (operation) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-public-verify-test-"));
  try {
    return operation(root);
  } finally {
    rmSync(root, { force: true, recursive: true });
  }
};

test("inventory requires the universal-first closed target catalog", () => {
  assert.equal(validateInventory(validInventory()).entries[0].target, "universal");

  const missing = validInventory();
  missing.entries.pop();
  assert.throws(() => validateInventory(missing), /exact target set/u);

  const reordered = validInventory();
  [reordered.entries[0], reordered.entries[1]] = [reordered.entries[1], reordered.entries[0]];
  assert.throws(() => validateInventory(reordered), /exact target set/u);

  const unexpected = validInventory();
  unexpected.entries[6] = { ...unexpected.entries[6], target: "freebsd-x64" };
  assert.throws(() => validateInventory(unexpected), /exact target set/u);
});

test("checksum records reject path traversal and duplicates", () => {
  const hash = "a".repeat(64);
  assert.deepEqual([...parseChecksums(`${hash}  archive.vsix\n`).keys()], ["archive.vsix"]);
  assert.throws(() => parseChecksums(`${hash}  ../archive.vsix\n`), /invalid/u);
  assert.throws(
    () => parseChecksums(`${hash}  archive.vsix\n${hash}  archive.vsix\n`),
    /duplicate/u,
  );
});

test("Marketplace metadata requires every exact version and target tuple", () => {
  const downloads = marketplaceDownloads(loadMarketplace(), VERSION);
  assert.deepEqual([...downloads.keys()], EXPECTED_TARGETS);

  const missing = loadMarketplace();
  missing.results[0].extensions[0].versions.pop();
  assert.throws(() => marketplaceDownloads(missing, VERSION), /exact target set/u);

  const duplicate = loadMarketplace();
  duplicate.results[0].extensions[0].versions.push(
    structuredClone(duplicate.results[0].extensions[0].versions[0]),
  );
  assert.throws(() => marketplaceDownloads(duplicate, VERSION), /duplicate target universal/u);

  const stale = loadMarketplace();
  stale.results[0].extensions[0].versions[0].version = "3.16.0";
  assert.throws(() => marketplaceDownloads(stale, VERSION), /exact target set/u);
});

test("Open VSX exact endpoint metadata rejects universal fallback", () => {
  const metadata = {
    namespace: "fallow-rs",
    name: "fallow-vscode",
    version: VERSION,
    targetPlatform: "linux-x64",
    files: { download: "https://example.invalid/linux-x64.vsix" },
  };
  assert.equal(
    openVsxDownload(metadata, VERSION, "linux-x64"),
    "https://example.invalid/linux-x64.vsix",
  );
  assert.throws(
    () => openVsxDownload({ ...metadata, targetPlatform: "universal" }, VERSION, "linux-x64"),
    /different target/u,
  );
  assert.throws(
    () => openVsxDownload({ ...metadata, version: "3.16.0" }, VERSION, "linux-x64"),
    /version mismatch/u,
  );
});

test("Open VSX metadata URLs always select an exact target", () => {
  assert.equal(
    openVsxMetadataUrl(VERSION, "universal"),
    `https://open-vsx.org/api/fallow-rs/fallow-vscode/universal/${VERSION}`,
  );
  assert.equal(
    openVsxMetadataUrl(VERSION, "linux-x64"),
    `https://open-vsx.org/api/fallow-rs/fallow-vscode/linux-x64/${VERSION}`,
  );
});

test("registry metadata rejects rate limits and non-JSON responses", async () => {
  const originalFetch = globalThis.fetch;
  try {
    globalThis.fetch = async () => new Response("rate limited", { status: 429 });
    await assert.rejects(fetchJson("https://example.invalid/metadata"), /HTTP 429/u);

    globalThis.fetch = async () =>
      new Response("<html>not registry metadata</html>", {
        headers: { "content-type": "text/html" },
        status: 200,
      });
    await assert.rejects(fetchJson("https://example.invalid/metadata"), /JSON/u);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("normalized payload verification ignores filesystem metadata but not content", () =>
  withTemporaryDirectory((root) => {
    const extension = join(root, "extension");
    mkdirSync(join(extension, "dist"), { recursive: true });
    writeFileSync(join(extension, "package.json"), '{"name":"fallow-vscode"}\n');
    writeFileSync(join(extension, "dist", "extension.js"), "export {};\n");
    const before = computePayload(root);
    assert.equal(before.fileCount, 2);

    writeFileSync(join(extension, "dist", "extension.js"), "export const changed = true;\n");
    assert.notEqual(computePayload(root).sha256, before.sha256);
  }));

test("semantic payload verification rejects a registry package with changed content", () =>
  withTemporaryDirectory((root) => {
    const extension = join(root, "extension");
    mkdirSync(extension, { recursive: true });
    writeFileSync(
      join(root, "extension.vsixmanifest"),
      `<Identity Id="fallow-vscode" Version="${VERSION}" Publisher="fallow-rs" TargetPlatform="linux-x64" />`,
    );
    writeFileSync(
      join(extension, "package.json"),
      JSON.stringify({ name: "fallow-vscode", publisher: "fallow-rs", version: VERSION }),
    );
    const entry = entryFor("linux-x64");
    writeModeRecords(extension, entry);
    const extensionScript = join(extension, "dist", "extension.js");
    writeFileSync(extensionScript, "export {};\n");
    entry.payload = computePayload(root);
    verifyExtractedPayload(root, entry);

    writeFileSync(extensionScript, "export const changed = true;\n");
    assert.throws(() => verifyExtractedPayload(root, entry), /payload mismatch/u);
    writeFileSync(extensionScript, "export {};\n");

    chmodSync(join(extension, entry.sidecar[0].path), 0o644);
    assert.throws(() => verifyExtractedPayload(root, entry), /archived mode mismatch/u);
    chmodSync(join(extension, entry.sidecar[0].path), entry.sidecar[0].mode);
    writeFileSync(join(extension, "package.json"), "{}\n");
    assert.throws(() => verifyExtractedPayload(root, entry), /package publisher mismatch/u);
  }));

test("registry propagation retry succeeds within its bound and rejects exhaustion", async () => {
  assert.equal(await retry("default fixture", async () => "ready"), "ready");

  let attempts = 0;
  const result = await retry(
    "fixture registry",
    async () => {
      attempts += 1;
      if (attempts < 3) throw new Error("not propagated");
      return "ready";
    },
    { attempts: 3, retryMs: 0 },
  );
  assert.equal(result, "ready");
  assert.equal(attempts, 3);

  await assert.rejects(
    retry("fixture registry", async () => Promise.reject(new Error("still missing")), {
      attempts: 2,
      retryMs: 0,
    }),
    /did not become ready after 2 attempts/u,
  );
});

test("node scripts/vscode-public-verify.mjs runs main and reads the artifact directory", () => {
  const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const artifactDir = mkdtempSync(join(tmpdir(), "fallow-vscode-start-"));
  try {
    // An empty directory has no inventory, so main fails before any registry call.
    const result = spawnSync(
      process.execPath,
      ["scripts/vscode-public-verify.mjs", "--artifact-dir", artifactDir],
      { cwd: repoRoot, encoding: "utf8" },
    );
    assert.equal(result.status, 1, result.stderr);
    assert.equal(result.stdout, "");
    assert.match(result.stderr, /ENOENT/u);
    assert.ok(
      result.stderr.includes(join(artifactDir, "inventory.json")),
      `stderr does not name the missing inventory: ${result.stderr}`,
    );
  } finally {
    rmSync(artifactDir, { force: true, recursive: true });
  }
});

test("fetchHttpsBounded enforces HTTPS, credential rejection, and hop limits", async () => {
  const originalFetch = globalThis.fetch;
  try {
    await assert.rejects(
      fetchHttpsBounded("https://user:pass@example.invalid/a.vsix"),
      /must not embed credentials/u,
    );

    globalThis.fetch = async () =>
      new Response(null, {
        status: 302,
        headers: { location: "http://example.invalid/down.vsix" },
      });
    await assert.rejects(fetchHttpsBounded("https://example.invalid/a.vsix"), /must use HTTPS/u);

    let hops = 0;
    globalThis.fetch = async () => {
      hops += 1;
      return new Response(null, {
        status: 302,
        headers: { location: `https://example.invalid/hop-${hops}.vsix` },
      });
    };
    await assert.rejects(
      fetchHttpsBounded("https://example.invalid/start.vsix", {}, 2),
      /exceeded maximum redirect count/u,
    );
    assert.equal(hops, 3);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("downloadToFile aborts and unlinks files exceeding maxBytes", async () => {
  const originalFetch = globalThis.fetch;
  await withTemporaryDirectory(async (root) => {
    const dest = join(root, "oversize.vsix");
    try {
      globalThis.fetch = async () =>
        new Response(
          new ReadableStream({
            start(controller) {
              controller.enqueue(new Uint8Array(64));
              controller.enqueue(new Uint8Array(64));
              controller.close();
            },
          }),
          { status: 200 },
        );
      await assert.rejects(
        downloadToFile("https://example.invalid/oversize.vsix", dest, 100),
        /exceeds maximum download size/u,
      );
      assert.equal(existsSync(dest), false, "partial oversized file must be unlinked");
    } finally {
      globalThis.fetch = originalFetch;
    }
  });
});

test(
  "extractVsix rejects path traversal and symlink entries before extraction",
  { skip: process.platform === "win32" && "unzip -Z test uses python3 zipfile + POSIX unzip" },
  () =>
    withTemporaryDirectory((root) => {
      const makeZip = (name, script) => {
        const archive = join(root, name);
        const res = spawnSync("python3", ["-c", script, archive], { encoding: "utf8" });
        assert.equal(res.status, 0, res.stderr);
        return archive;
      };

      const traversalArchive = makeZip(
        "traversal.vsix",
        `import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as zf:
    zf.writestr("../escape.txt", "boom")
`,
      );
      assert.throws(
        () => extractVsix(traversalArchive, join(root, "out-traversal")),
        /traverses parent directory/u,
      );

      const symlinkArchive = makeZip(
        "symlink.vsix",
        `import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as zf:
    info = zipfile.ZipInfo("extension/link")
    info.create_system = 3
    info.external_attr = (0o120777 << 16)
    zf.writestr(info, "/etc/passwd")
`,
      );
      assert.throws(
        () => extractVsix(symlinkArchive, join(root, "out-symlink")),
        /unsupported entry mode/u,
      );
    }),
);

test("computePayload rejects symlinked extension root", () =>
  withTemporaryDirectory((root) => {
    const outside = join(root, "outside");
    mkdirSync(outside, { recursive: true });
    writeFileSync(join(outside, "package.json"), "{}");
    const extracted = join(root, "extracted");
    mkdirSync(extracted, { recursive: true });
    symlinkSync(outside, join(extracted, "extension"));
    assert.throws(() => computePayload(extracted), /must not be a symlink/u);
  }));
