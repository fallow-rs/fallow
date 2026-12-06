import * as path from "node:path";
import { describe, expect, it, vi, beforeEach } from "vitest";

let mockFiles: Record<string, string | Buffer> = {};
let mockExecOutput = "";
let mockExecError = false;
let mockSignatureValid = true;
let mockHashInput = "";

vi.mock("node:fs", () => ({
  existsSync: (p: string) => p in mockFiles,
  readFileSync: (p: string) => {
    if (p in mockFiles) return mockFiles[p];
    throw new Error("ENOENT");
  },
  writeFileSync: (p: string, content: string | Buffer) => {
    mockFiles[p] = content;
  },
  unlinkSync: (p: string) => {
    delete mockFiles[p];
  },
  mkdirSync: () => {},
  readdirSync: (dir: string) => {
    const prefix = `${dir}${path.sep}`;
    return Object.keys(mockFiles)
      .filter((p) => p.startsWith(prefix))
      .map((p) => p.slice(prefix.length))
      .filter((name) => !name.includes(path.sep));
  },
}));

// getBinaryVersion now uses promisify(execFile). promisify resolves with the
// callback's second argument, so the mock hands back `{ stdout, stderr }` to
// match the shape getBinaryVersion destructures.
vi.mock("node:child_process", () => ({
  execFile: (...args: unknown[]) => {
    const cb = args[args.length - 1] as (
      err: Error | null,
      result?: { stdout: string; stderr: string },
    ) => void;
    if (mockExecError) {
      cb(new Error("exec failed"));
      return;
    }
    cb(null, { stdout: mockExecOutput, stderr: "" });
  },
}));

vi.mock("node:crypto", () => ({
  createPublicKey: () => ({ type: "mock-public-key" }),
  createHash: () => ({
    update(data: string | Buffer) {
      mockHashInput = Buffer.isBuffer(data) ? data.toString("utf8") : data;
      return this;
    },
    digest(encoding: string) {
      if (encoding !== "hex") {
        throw new Error("unsupported encoding");
      }

      return Buffer.from(mockHashInput, "utf8").toString("hex").padEnd(64, "0").slice(0, 64);
    },
  }),
  verify: () => mockSignatureValid,
}));

vi.mock("@noble/post-quantum/ml-dsa.js", () => ({
  ml_dsa65: {
    verify: () => mockSignatureValid,
  },
}));

vi.mock("vscode", () => ({
  extensions: {
    getExtension: () => ({
      packageJSON: { version: "2.26.0" },
    }),
  },
}));

import {
  getInstalledBinaryPath,
  getInstalledCliPath,
  getBinaryVersion,
  matchesExtensionVersion,
  platformTargetFor,
  readVersionMarker,
  releaseApiUrlForVersion,
  sweepOrphanTempFiles,
  verifyBinarySignature,
  writeVersionMarker,
} from "../src/download.js";

const fakeContext = {
  globalStorageUri: { fsPath: "/storage" },
} as any;

const binDir = path.join("/storage", "bin");
const lspPath = path.join(binDir, "fallow-lsp");
const cliPath = path.join(binDir, "fallow");
const lspSigPath = `${lspPath}.sig`;
const cliSigPath = `${cliPath}.sig`;
const lspMldsaSigPath = `${lspPath}.mldsa65.sig`;
const cliMldsaSigPath = `${cliPath}.mldsa65.sig`;
const lspDigestPath = `${lspPath}.sha256`;
const cliDigestPath = `${cliPath}.sha256`;
const versionPath = path.join(binDir, ".fallow-version");
const binaryBytes = Buffer.from("signed-binary");
const signatureBytes = Buffer.alloc(64, 1);
const digestHex = Buffer.from("signed-binary", "utf8").toString("hex").padEnd(64, "0").slice(0, 64);

describe("writeVersionMarker / readVersionMarker", () => {
  beforeEach(() => {
    mockFiles = {};
  });

  it("round-trips a version string", () => {
    writeVersionMarker(binDir, "2.26.1");
    expect(readVersionMarker(binDir)).toBe("2.26.1");
  });

  it("returns null when no marker exists", () => {
    expect(readVersionMarker(binDir)).toBeNull();
  });

  it("trims whitespace from marker content", () => {
    mockFiles[versionPath] = "  2.26.1\n";
    expect(readVersionMarker(binDir)).toBe("2.26.1");
  });

  it("returns null for empty marker file", () => {
    mockFiles[versionPath] = "  ";
    expect(readVersionMarker(binDir)).toBeNull();
  });
});

describe("matchesExtensionVersion", () => {
  beforeEach(() => {
    mockFiles = {};
    mockExecOutput = "";
    mockExecError = false;
  });

  it("keeps the mismatched binary on disk, ready as the fallback while its release is missing", async () => {
    for (const f of [
      lspPath,
      lspSigPath,
      lspDigestPath,
      cliPath,
      cliSigPath,
      cliDigestPath,
      versionPath,
    ]) {
      mockFiles[f] = "x";
    }
    // Extension is 2.26.0 (vscode mock); the CLI reports a stale version.
    mockExecOutput = "fallow 2.25.0\n";

    const ok = await matchesExtensionVersion(binDir, cliPath, "CLI");

    expect(ok).toBe(false);
    // A version mismatch is not a trust failure: the verified binary and its
    // sidecars stay until a download of the matching version replaces them,
    // so an install keeps working while the new release is not published yet.
    expect(cliPath in mockFiles).toBe(true);
    expect(cliSigPath in mockFiles).toBe(true);
    expect(cliDigestPath in mockFiles).toBe(true);
    expect(lspPath in mockFiles).toBe(true);
    expect(lspSigPath in mockFiles).toBe(true);
    expect(lspDigestPath in mockFiles).toBe(true);
    expect(versionPath in mockFiles).toBe(true);
  });

  it("returns true (no purge) when the binary version matches the extension", async () => {
    mockFiles[cliPath] = "x";
    mockExecOutput = "fallow 2.26.0\n";
    expect(await matchesExtensionVersion(binDir, cliPath, "CLI")).toBe(true);
    expect(cliPath in mockFiles).toBe(true);
  });
});

describe("getBinaryVersion", () => {
  beforeEach(() => {
    mockExecOutput = "";
    mockExecError = false;
    mockSignatureValid = true;
    mockHashInput = "";
  });

  it("parses version from fallow-lsp output", async () => {
    mockExecOutput = "fallow-lsp 2.25.0\n";
    expect(await getBinaryVersion("/bin/fallow-lsp")).toBe("2.25.0");
  });

  it("parses version from fallow CLI output", async () => {
    mockExecOutput = "fallow 2.88.1\n";
    expect(await getBinaryVersion("/bin/fallow")).toBe("2.88.1");
  });

  it("ignores the npm shim's appended verified line", async () => {
    mockExecOutput = "fallow-lsp 2.88.1\nverified: yes (sentinel /Users/me/.cache/2.0.0/x)\n";
    expect(await getBinaryVersion("/bin/fallow-lsp")).toBe("2.88.1");
  });

  it("does not mistake a Node crash banner for the fallow version", async () => {
    // A resolved npm shim that cannot find its platform binary can surface a
    // Node banner; that bare semver must not be read as the fallow version.
    mockExecOutput = "Cannot find module 'detect-libc'\nNode.js v22.22.1\n";
    expect(await getBinaryVersion("/bin/fallow-lsp")).toBeNull();
  });

  it("does not match a stray semver in a sentinel path with no version line", async () => {
    mockExecOutput = "verified: yes (sentinel /Users/me/.cache/fallow/2.0.0/sentinel)\n";
    expect(await getBinaryVersion("/bin/fallow-lsp")).toBeNull();
  });

  it("returns null on exec failure", async () => {
    mockExecError = true;
    expect(await getBinaryVersion("/bin/fallow-lsp")).toBeNull();
  });

  it("returns null on unparsable output", async () => {
    mockExecOutput = "unknown";
    expect(await getBinaryVersion("/bin/fallow-lsp")).toBeNull();
  });
});

describe("verifyBinarySignature", () => {
  beforeEach(() => {
    mockFiles = {};
    mockSignatureValid = true;
  });

  it("returns true when the binary and signature verify", () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;

    expect(verifyBinarySignature(lspPath)).toBe(true);
  });

  it("returns false when the signature file is missing", () => {
    mockFiles[lspPath] = binaryBytes;

    expect(verifyBinarySignature(lspPath)).toBe(false);
  });

  it("returns false when crypto verification fails", () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockSignatureValid = false;

    expect(verifyBinarySignature(lspPath)).toBe(false);
  });
});

describe("platformTargetFor", () => {
  it("maps Windows arm64 to the MSVC target", () => {
    expect(platformTargetFor("win32", "arm64")).toBe("win32-arm64-msvc");
  });

  it("keeps existing Windows x64 mapping", () => {
    expect(platformTargetFor("win32", "x64")).toBe("win32-x64-msvc");
  });

  it("returns null for unsupported targets", () => {
    expect(platformTargetFor("win32", "ia32")).toBeNull();
    expect(platformTargetFor("freebsd", "x64")).toBeNull();
  });
});

describe("releaseApiUrlForVersion", () => {
  it("targets the release tag when the extension version is known", () => {
    expect(releaseApiUrlForVersion("2.26.0")).toBe(
      "https://api.github.com/repos/fallow-rs/fallow/releases/tags/v2.26.0",
    );
  });

  it("falls back to the latest release only when the extension version is unavailable", () => {
    expect(releaseApiUrlForVersion(null)).toBe(
      "https://api.github.com/repos/fallow-rs/fallow/releases/latest",
    );
  });
});

describe("getInstalledBinaryPath", () => {
  beforeEach(() => {
    mockFiles = {};
    mockExecOutput = "";
    mockExecError = false;
    mockSignatureValid = true;
  });

  it("returns null when no binary exists", async () => {
    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
  });

  it("returns path when version marker matches", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockFiles[lspMldsaSigPath] = signatureBytes;
    mockFiles[versionPath] = "2.26.0";

    expect(await getInstalledBinaryPath(fakeContext)).toBe(lspPath);
  });

  it("returns null for a stale LSP binary but leaves it and its siblings on disk", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockFiles[lspMldsaSigPath] = signatureBytes;
    mockFiles[cliPath] = binaryBytes;
    mockFiles[cliSigPath] = signatureBytes;
    mockFiles[cliMldsaSigPath] = signatureBytes;
    mockFiles[versionPath] = "2.25.0";

    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
    // Stale, not untrusted: the LSP binary and its sidecar stay as the fallback.
    expect(mockFiles[lspPath]).toBe(binaryBytes);
    expect(mockFiles[lspSigPath]).toBe(signatureBytes);
    expect(mockFiles[cliPath]).not.toBeUndefined();
    expect(mockFiles[cliSigPath]).not.toBeUndefined();
    expect(mockFiles[versionPath]).not.toBeUndefined();
  });

  it("falls back to --version when no marker exists", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockExecOutput = "fallow-lsp 2.26.0\n";

    expect(await getInstalledBinaryPath(fakeContext)).toBe(lspPath);
  });

  it("treats unknown version as stale (null --version, no marker)", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockExecError = true;

    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
    expect(mockFiles[lspPath]).toBe(binaryBytes);
  });

  it("treats mismatched --version as stale when no marker", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockExecOutput = "fallow-lsp 2.24.0\n";

    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
    expect(mockFiles[lspPath]).toBe(binaryBytes);
  });

  it("treats missing signature as stale without executing the binary", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockExecOutput = "fallow-lsp 2.26.0\n";

    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
    expect(mockFiles[lspPath]).toBeUndefined();
  });

  it("does not reuse a binary that has only a matching digest marker", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspDigestPath] = digestHex;
    mockFiles[versionPath] = "2.26.0";

    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
    expect(mockFiles[lspPath]).toBeUndefined();
    expect(mockFiles[lspDigestPath]).toBeUndefined();
  });

  it("treats invalid signature as stale and purges only that binary", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockFiles[cliPath] = binaryBytes;
    mockFiles[cliSigPath] = signatureBytes;
    mockFiles[versionPath] = "2.26.0";
    mockSignatureValid = false;

    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
    expect(mockFiles[lspPath]).toBeUndefined();
    expect(mockFiles[cliPath]).toBe(binaryBytes);
    expect(mockFiles[versionPath]).toBe("2.26.0");
  });

  it("keeps an unverified binary while another window holds the install lock", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockFiles[path.join(binDir, ".install.lock")] = "4242";
    mockSignatureValid = false;

    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
    expect(mockFiles[lspPath]).toBe(binaryBytes);
    expect(mockFiles[lspSigPath]).toBe(signatureBytes);
  });

  it("does not fall back to digest markers when a signature file is present but invalid", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockFiles[lspDigestPath] = digestHex;
    mockFiles[versionPath] = "2.26.0";
    mockSignatureValid = false;

    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
    expect(mockFiles[lspPath]).toBeUndefined();
    expect(mockFiles[lspSigPath]).toBeUndefined();
    expect(mockFiles[lspDigestPath]).toBeUndefined();
  });

  it("purges only the unsigned binary when a digest marker does not match either", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspDigestPath] = "0".repeat(64);
    mockFiles[cliPath] = binaryBytes;
    mockFiles[cliDigestPath] = "0".repeat(64);
    mockFiles[versionPath] = "2.26.0";

    expect(await getInstalledBinaryPath(fakeContext)).toBeNull();
    expect(mockFiles[lspPath]).toBeUndefined();
    expect(mockFiles[lspDigestPath]).toBeUndefined();
    expect(mockFiles[cliPath]).toBe(binaryBytes);
    expect(mockFiles[cliDigestPath]).toBe("0".repeat(64));
  });
});

describe("getInstalledCliPath", () => {
  beforeEach(() => {
    mockFiles = {};
    mockExecOutput = "";
    mockExecError = false;
    mockSignatureValid = true;
  });

  it("returns the CLI path when the managed install is signed and current", async () => {
    mockFiles[cliPath] = binaryBytes;
    mockFiles[cliSigPath] = signatureBytes;
    mockFiles[cliMldsaSigPath] = signatureBytes;
    mockFiles[versionPath] = "2.26.0";
    mockExecOutput = "fallow 2.26.0\n";

    expect(await getInstalledCliPath(fakeContext)).toBe(cliPath);
  });

  it("does not reuse a CLI binary that has only a matching digest marker", async () => {
    mockFiles[cliPath] = binaryBytes;
    mockFiles[cliDigestPath] = digestHex;
    mockFiles[versionPath] = "2.26.0";
    mockExecOutput = "fallow 2.26.0\n";

    expect(await getInstalledCliPath(fakeContext)).toBeNull();
    expect(mockFiles[cliPath]).toBeUndefined();
  });

  it("treats a stale CLI binary as stale even when the shared marker is current", async () => {
    mockFiles[cliPath] = binaryBytes;
    mockFiles[cliSigPath] = signatureBytes;
    mockFiles[cliMldsaSigPath] = signatureBytes;
    mockFiles[versionPath] = "2.26.0";
    mockExecOutput = "fallow 2.25.0\n";

    expect(await getInstalledCliPath(fakeContext)).toBeNull();
    expect(mockFiles[cliPath]).toBe(binaryBytes);
    expect(mockFiles[cliSigPath]).toBe(signatureBytes);
  });

  it("retries a missing managed CLI without purging a trusted LSP binary", async () => {
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockFiles[cliPath] = binaryBytes;
    mockFiles[cliSigPath] = signatureBytes;
    mockFiles[versionPath] = "2.26.0";
    mockSignatureValid = false;

    expect(await getInstalledCliPath(fakeContext)).toBeNull();
    expect(mockFiles[cliPath]).toBeUndefined();
    expect(mockFiles[lspPath]).toBe(binaryBytes);
    expect(mockFiles[lspSigPath]).toBe(signatureBytes);
  });
});

describe("sweepOrphanTempFiles", () => {
  // A pid that is NOT this process. The tests that delete its temps stub
  // `process.kill` to report that no such process runs.
  const orphanPid = process.pid + 1;
  const orphanBinary = path.join(binDir, `.fallow-lsp.${orphanPid}.1.tmp`);
  const orphanSig = `${orphanBinary}.sig`;
  const orphanDigest = `${orphanBinary}.sha256`;

  beforeEach(() => {
    mockFiles = {};
  });

  it("unlinks orphaned temp binaries and their sidecars from a crashed download", ({
    onTestFinished,
  }) => {
    const kill = vi.spyOn(process, "kill").mockImplementation((pid) => {
      if (pid === orphanPid) {
        throw Object.assign(new Error("ESRCH"), { code: "ESRCH" });
      }
      return true;
    });
    onTestFinished(() => kill.mockRestore());
    mockFiles[orphanBinary] = binaryBytes;
    mockFiles[orphanSig] = signatureBytes;
    mockFiles[orphanDigest] = digestHex;

    sweepOrphanTempFiles(binDir);

    expect(orphanBinary in mockFiles).toBe(false);
    expect(orphanSig in mockFiles).toBe(false);
    expect(orphanDigest in mockFiles).toBe(false);
  });

  it("spares installed binaries, sidecars, the version marker, and the lock", ({
    onTestFinished,
  }) => {
    const kill = vi.spyOn(process, "kill").mockImplementation(() => {
      throw Object.assign(new Error("ESRCH"), { code: "ESRCH" });
    });
    onTestFinished(() => kill.mockRestore());
    mockFiles[lspPath] = binaryBytes;
    mockFiles[lspSigPath] = signatureBytes;
    mockFiles[cliPath] = binaryBytes;
    mockFiles[cliDigestPath] = digestHex;
    mockFiles[versionPath] = "2.26.0";
    mockFiles[path.join(binDir, ".install.lock")] = "123";
    mockFiles[orphanBinary] = binaryBytes;

    sweepOrphanTempFiles(binDir);

    expect(orphanBinary in mockFiles).toBe(false);
    expect(lspPath in mockFiles).toBe(true);
    expect(lspSigPath in mockFiles).toBe(true);
    expect(cliPath in mockFiles).toBe(true);
    expect(cliDigestPath in mockFiles).toBe(true);
    expect(versionPath in mockFiles).toBe(true);
    expect(path.join(binDir, ".install.lock") in mockFiles).toBe(true);
  });

  it("never deletes a live temp owned by the current process", () => {
    const livePid = process.pid;
    const liveBinary = path.join(binDir, `.fallow.${livePid}.2.tmp`);
    const liveSig = `${liveBinary}.sig`;
    mockFiles[liveBinary] = binaryBytes;
    mockFiles[liveSig] = signatureBytes;

    sweepOrphanTempFiles(binDir);

    expect(liveBinary in mockFiles).toBe(true);
    expect(liveSig in mockFiles).toBe(true);
  });

  it("spares the live temp files of another window", () => {
    const siblingBinary = path.join(binDir, `.fallow.${process.ppid}.1.tmp`);
    const siblingSig = `${siblingBinary}.sig`;
    mockFiles[siblingBinary] = binaryBytes;
    mockFiles[siblingSig] = signatureBytes;

    sweepOrphanTempFiles(binDir);

    expect(siblingBinary in mockFiles).toBe(true);
    expect(siblingSig in mockFiles).toBe(true);
  });

  it("spares the temp files of a running process of another user", ({ onTestFinished }) => {
    const kill = vi.spyOn(process, "kill").mockImplementation(() => {
      throw Object.assign(new Error("EPERM"), { code: "EPERM" });
    });
    onTestFinished(() => kill.mockRestore());
    mockFiles[orphanBinary] = binaryBytes;

    sweepOrphanTempFiles(binDir);

    expect(orphanBinary in mockFiles).toBe(true);
  });

  it("treats pid 0 as an orphan, since it names no download", () => {
    const pidZero = path.join(binDir, ".fallow.0.1.tmp");
    mockFiles[pidZero] = binaryBytes;

    sweepOrphanTempFiles(binDir);

    expect(pidZero in mockFiles).toBe(false);
  });

  it("is a no-op when the bin directory cannot be read", () => {
    expect(() => sweepOrphanTempFiles(path.join("/storage", "missing"))).not.toThrow();
  });
});
