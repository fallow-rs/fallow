import { posix as posixPath, win32 as win32Path } from "node:path";
import { describe, expect, it, vi, beforeEach } from "vitest";

// Mocked OS so the resolver can be exercised deterministically for win32 and
// linux from a darwin host (the real failure platforms in issue #1359).
let mockPlatform: NodeJS.Platform = "linux";
let mockArch = "x64";

// Mocked filesystem: `mockExistsSync` decides which candidate paths "exist",
// and `mockDirs` marks which of those are directories (for lspPath dir support).
let mockExistsSync: (p: string) => boolean = () => false;
let mockDirs: ReadonlySet<string> = new Set();
let mockRealpaths: Readonly<Record<string, string>> = {};

vi.mock("node:os", () => ({
  platform: () => mockPlatform,
  arch: () => mockArch,
}));

vi.mock("node:fs", () => ({
  existsSync: (p: string) => mockExistsSync(p),
  statSync: (p: string) => ({
    isDirectory: () => mockDirs.has(p),
    isFile: () => mockExistsSync(p) && !mockDirs.has(p),
  }),
  realpathSync: Object.assign((p: string) => mockRealpaths[p] ?? p, {
    native: (p: string) => mockRealpaths[p] ?? p,
  }),
}));

// `node:path` resolves separators per the HOST os, but the resolver under test
// runs on the user's real platform. To exercise Windows backslash handling from
// a POSIX CI host, delegate to `path.win32` / `path.posix` based on
// `mockPlatform`.
vi.mock("node:path", async () => {
  const actual = await vi.importActual<typeof import("node:path")>("node:path");
  const select = (): typeof import("node:path") =>
    mockPlatform === "win32" ? actual.win32 : actual.posix;
  return {
    // Re-export the real flavors so the test's own path helper can pick the
    // matching one explicitly.
    win32: actual.win32,
    posix: actual.posix,
    join: (...segments: string[]) => select().join(...segments),
    dirname: (p: string) => select().dirname(p),
    basename: (p: string, ext?: string) => select().basename(p, ext),
    extname: (p: string) => select().extname(p),
    isAbsolute: (p: string) => select().isAbsolute(p),
    resolve: (...segments: string[]) => select().resolve(...segments),
    relative: (from: string, to: string) => select().relative(from, to),
    get sep() {
      return select().sep;
    },
    get delimiter() {
      return select().delimiter;
    },
  };
});

let mockWorkspaceTrusted = true;

vi.mock("vscode", () => ({
  workspace: {
    workspaceFolders: undefined as Array<{ uri: { fsPath: string } }> | undefined,
    get isTrusted() {
      return mockWorkspaceTrusted;
    },
  },
}));

import * as vscode from "vscode";
import {
  findBinaryInPath,
  findLocalBinary,
  findLocalLspBinary,
  platformPackageNames,
  resolveConfiguredBinaryPath,
} from "../src/binary-utils.js";

/** The path flavor matching the currently mocked platform (mirrors the source). */
const path = (): typeof posixPath => (mockPlatform === "win32" ? win32Path : posixPath);

const setWorkspace = (root: string | null): void => {
  (vscode.workspace as { workspaceFolders: unknown }).workspaceFolders = root
    ? [{ uri: { fsPath: root } }]
    : undefined;
};

/** A node_modules path for the real native binary under a platform package. */
const nativePath = (root: string, pkg: string, name: string, ext: string): string =>
  path().join(root, "node_modules", ...pkg.split("/"), `${name}${ext}`);

beforeEach(() => {
  mockPlatform = "linux";
  mockArch = "x64";
  mockExistsSync = () => false;
  mockDirs = new Set();
  mockRealpaths = {};
  mockWorkspaceTrusted = true;
  setWorkspace(null);
});

describe("platformPackageNames", () => {
  it("maps win32 x64/arm64 to the msvc packages", () => {
    expect(platformPackageNames("win32", "x64")).toEqual(["@fallow-cli/win32-x64-msvc"]);
    expect(platformPackageNames("win32", "arm64")).toEqual(["@fallow-cli/win32-arm64-msvc"]);
  });

  it("returns both gnu and musl on a glibc linux host, gnu first", () => {
    expect(platformPackageNames("linux", "x64", "gnu")).toEqual([
      "@fallow-cli/linux-x64-gnu",
      "@fallow-cli/linux-x64-musl",
    ]);
  });

  it("returns both gnu and musl on a musl linux host, musl first", () => {
    expect(platformPackageNames("linux", "arm64", "musl")).toEqual([
      "@fallow-cli/linux-arm64-musl",
      "@fallow-cli/linux-arm64-gnu",
    ]);
  });

  it("returns empty for unsupported platform/arch", () => {
    expect(platformPackageNames("win32", "ia32")).toEqual([]);
    expect(platformPackageNames("aix", "x64")).toEqual([]);
  });
});

describe("findLocalBinary - win32 (issue #1359)", () => {
  beforeEach(() => {
    mockPlatform = "win32";
    mockArch = "x64";
    setWorkspace("C:\\project");
  });

  it("resolves the real .exe in the @fallow-cli platform package, not the .bin shim", () => {
    // The .bin entry npm creates on Windows is fallow-lsp.cmd (a launcher shim),
    // which child_process/the LSP client cannot spawn directly. The native exe
    // lives in the platform package and must be the resolved target.
    const expected = nativePath("C:\\project", "@fallow-cli/win32-x64-msvc", "fallow-lsp", ".exe");
    mockExistsSync = (p) => p === expected;

    expect(findLocalBinary("fallow-lsp")).toBe(expected);
  });

  it("does NOT return a node_modules/.bin shim on Windows (it is not spawnable)", () => {
    // Only the .bin shim "exists"; the native exe does not. There is no usable
    // local target on Windows in that state, so resolution must be null rather
    // than an unspawnable .cmd under .bin. npm creates `<name>.cmd` (plus a
    // `.ps1`) under .bin on Windows, never a bare `.exe`, so probe the real
    // artifact name to guard against findBinShim ever returning a .cmd path.
    const binCmd = path().join("C:\\project", "node_modules", ".bin", "fallow-lsp.cmd");
    mockExistsSync = (p) => p === binCmd;

    expect(findLocalBinary("fallow-lsp")).toBeNull();
  });
});

describe("findLocalBinary - unix", () => {
  beforeEach(() => {
    mockPlatform = "linux";
    mockArch = "x64";
    setWorkspace("/workspace/project");
  });

  it("prefers the native platform-package binary when present", () => {
    const expected = nativePath(
      "/workspace/project",
      "@fallow-cli/linux-x64-gnu",
      "fallow-lsp",
      "",
    );
    mockExistsSync = (p) => p === expected;

    expect(findLocalBinary("fallow-lsp")).toBe(expected);
  });

  it("falls back to the extensionless node_modules/.bin shim (it is spawnable on unix)", () => {
    const shim = path().join("/workspace/project", "node_modules", ".bin", "fallow-lsp");
    mockExistsSync = (p) => p === shim;

    expect(findLocalBinary("fallow-lsp")).toBe(shim);
  });

  it("returns null when no workspace folder is open", () => {
    setWorkspace(null);
    mockExistsSync = () => true;
    expect(findLocalBinary("fallow-lsp")).toBeNull();
  });

  it("resolves the musl package when gnu is absent", () => {
    const musl = nativePath("/workspace/project", "@fallow-cli/linux-x64-musl", "fallow", "");
    mockExistsSync = (p) => p === musl;

    expect(findLocalBinary("fallow")).toBe(musl);
  });
});

describe("findLocalLspBinary", () => {
  beforeEach(() => {
    mockPlatform = "linux";
    mockArch = "x64";
    setWorkspace("/workspace/project");
  });

  it("falls back to the multicall fallow binary as `fallow lsp-server`", () => {
    // Single-binary platform package: only `fallow` is present, so the LSP is
    // served by the multicall subcommand.
    const fallow = nativePath("/workspace/project", "@fallow-cli/linux-x64-gnu", "fallow", "");
    mockExistsSync = (p) => p === fallow;

    expect(findLocalLspBinary()).toEqual({ command: fallow, args: ["lsp-server"] });
  });

  it("prefers a real fallow-lsp over the multicall form when both exist", () => {
    const lsp = nativePath("/workspace/project", "@fallow-cli/linux-x64-gnu", "fallow-lsp", "");
    const fallow = nativePath("/workspace/project", "@fallow-cli/linux-x64-gnu", "fallow", "");
    mockExistsSync = (p) => p === lsp || p === fallow;

    expect(findLocalLspBinary()).toEqual({ command: lsp, args: [] });
  });

  it("falls back to the extensionless .bin shim (spawnable on unix) with no args", () => {
    const shim = path().join("/workspace/project", "node_modules", ".bin", "fallow-lsp");
    mockExistsSync = (p) => p === shim;

    expect(findLocalLspBinary()).toEqual({ command: shim, args: [] });
  });

  it("resolves the multicall fallow on win32 as fallow.exe lsp-server", () => {
    mockPlatform = "win32";
    setWorkspace("C:\\project");
    const fallow = nativePath("C:\\project", "@fallow-cli/win32-x64-msvc", "fallow", ".exe");
    mockExistsSync = (p) => p === fallow;

    expect(findLocalLspBinary()).toEqual({ command: fallow, args: ["lsp-server"] });
  });

  it("returns null when nothing is installed", () => {
    mockExistsSync = () => false;
    expect(findLocalLspBinary()).toBeNull();
  });

});

describe("findBinaryInPath - win32", () => {
  beforeEach(() => {
    mockPlatform = "win32";
    mockArch = "x64";
  });

  it("returns a bare .exe on PATH directly (real native binary)", () => {
    const exe = path().join("C:\\tools", "fallow-lsp.exe");
    mockExistsSync = (p) => p === exe;
    const original = process.env["PATH"];
    process.env["PATH"] = `C:\\tools${path().delimiter}C:\\other`;
    try {
      expect(findBinaryInPath("fallow-lsp")).toBe(exe);
    } finally {
      process.env["PATH"] = original;
    }
  });

  it("resolves a .cmd launcher shim on PATH to the sibling platform-package exe", () => {
    // npm i -g leaves fallow-lsp.cmd in the prefix bin dir; the real exe is in
    // the adjacent node_modules/@fallow-cli/<target>/.
    const cmd = path().join("C:\\npm-prefix", "fallow-lsp.cmd");
    const native = path().join(
      "C:\\npm-prefix",
      "node_modules",
      "@fallow-cli",
      "win32-x64-msvc",
      "fallow-lsp.exe",
    );
    mockExistsSync = (p) => p === cmd || p === native;
    const original = process.env["PATH"];
    process.env["PATH"] = "C:\\npm-prefix";
    try {
      expect(findBinaryInPath("fallow-lsp")).toBe(native);
    } finally {
      process.env["PATH"] = original;
    }
  });

  it("resolves a .cmd shim via the parent <dir>/../node_modules layout (npm prefix bin)", () => {
    // Standard `npm i -g fallow` on Windows: %APPDATA%\npm\fallow-lsp.cmd is the
    // shim and the package sits under %APPDATA%\npm\node_modules (a SIBLING of
    // the bin dir, not a child), so the second probe <shimDir>/../node_modules
    // must hit it. Putting bin in a `bin` subdir makes the two probes distinct.
    const cmd = path().join("C:\\npm-prefix", "bin", "fallow-lsp.cmd");
    const native = path().join(
      "C:\\npm-prefix",
      "node_modules",
      "@fallow-cli",
      "win32-x64-msvc",
      "fallow-lsp.exe",
    );
    mockExistsSync = (p) => p === cmd || p === native;
    const original = process.env["PATH"];
    process.env["PATH"] = "C:\\npm-prefix\\bin";
    try {
      expect(findBinaryInPath("fallow-lsp")).toBe(native);
    } finally {
      process.env["PATH"] = original;
    }
  });

  it("skips a .cmd shim whose native exe cannot be found rather than returning the shim", () => {
    const cmd = path().join("C:\\npm-prefix", "fallow-lsp.cmd");
    mockExistsSync = (p) => p === cmd;
    const original = process.env["PATH"];
    process.env["PATH"] = "C:\\npm-prefix";
    try {
      expect(findBinaryInPath("fallow-lsp")).toBeNull();
    } finally {
      process.env["PATH"] = original;
    }
  });

  it("strips surrounding double quotes from Windows PATH entries", () => {
    const exe = path().join("C:\\Program Files\\fallow", "fallow-lsp.exe");
    mockExistsSync = (p) => p === exe;
    const original = process.env["PATH"];
    process.env["PATH"] = `"C:\\Program Files\\fallow"${path().delimiter}C:\\other`;
    try {
      expect(findBinaryInPath("fallow-lsp")).toBe(exe);
    } finally {
      process.env["PATH"] = original;
    }
  });

  it("skips differently-cased Windows workspace PATH directories in Restricted Mode", () => {
    setWorkspace("C:\\Workspace\\Proj");
    mockWorkspaceTrusted = false;
    const workspaceExe = path().join("c:\\workspace\\proj\\bin", "fallow.exe");
    const globalExe = path().join("C:\\tools", "fallow.exe");
    mockExistsSync = (p) => p === workspaceExe || p === globalExe;
    const original = process.env["PATH"];
    process.env["PATH"] = `c:\\workspace\\proj\\bin${path().delimiter}C:\\tools`;
    try {
      expect(findBinaryInPath("fallow")).toBe(globalExe);
    } finally {
      process.env["PATH"] = original;
    }
  });
});

describe("findBinaryInPath - unix", () => {
  beforeEach(() => {
    mockPlatform = "linux";
    mockArch = "x64";
  });

  it("returns the first matching bare entry", () => {
    mockExistsSync = (p) => p.includes("/usr/local/bin");
    const original = process.env["PATH"];
    process.env["PATH"] = `/usr/bin${path().delimiter}/usr/local/bin`;
    try {
      expect(findBinaryInPath("fallow")).toBe(path().join("/usr/local/bin", "fallow"));
    } finally {
      process.env["PATH"] = original;
    }
  });

  it("skips relative PATH entries such as . and ./node_modules/.bin", () => {
    const relativeCandidate = path().join(".", "fallow");
    const relativeBinCandidate = path().join("./node_modules/.bin", "fallow");
    const trustedCandidate = path().join("/usr/local/bin", "fallow");
    mockExistsSync = (p) =>
      p === relativeCandidate || p === relativeBinCandidate || p === trustedCandidate;
    const original = process.env["PATH"];
    process.env["PATH"] = `.${path().delimiter}./node_modules/.bin${path().delimiter}/usr/local/bin`;
    try {
      expect(findBinaryInPath("fallow")).toBe(trustedCandidate);
    } finally {
      process.env["PATH"] = original;
    }
  });

  it("skips a directory named fallow on PATH", () => {
    const dirNamedFallow = path().join("/usr/bin", "fallow");
    const realBinary = path().join("/usr/local/bin", "fallow");
    mockDirs = new Set([dirNamedFallow]);
    mockExistsSync = (p) => p === dirNamedFallow || p === realBinary;
    const original = process.env["PATH"];
    process.env["PATH"] = `/usr/bin${path().delimiter}/usr/local/bin`;
    try {
      expect(findBinaryInPath("fallow")).toBe(realBinary);
    } finally {
      process.env["PATH"] = original;
    }
  });

  it("skips PATH directories inside a workspace folder in Restricted Mode", () => {
    setWorkspace("/workspace/untrusted");
    mockWorkspaceTrusted = false;
    const workspaceBin = path().join("/workspace/untrusted/bin", "fallow");
    const globalBin = path().join("/usr/local/bin", "fallow");
    mockExistsSync = (p) => p === workspaceBin || p === globalBin;
    const original = process.env["PATH"];
    process.env["PATH"] = `/workspace/untrusted/bin${path().delimiter}/usr/local/bin`;
    try {
      expect(findBinaryInPath("fallow")).toBe(globalBin);
      mockWorkspaceTrusted = true;
      expect(findBinaryInPath("fallow")).toBe(workspaceBin);
    } finally {
      process.env["PATH"] = original;
    }
  });

  it("skips workspace directory symlinks and file symlinks pointing into the workspace in Restricted Mode", () => {
    setWorkspace("/workspace/untrusted");
    mockWorkspaceTrusted = false;
    const dirSymlinkEntry = "/workspace/untrusted/link";
    const dirSymlinkBinary = path().join(dirSymlinkEntry, "fallow");
    const fileSymlinkBinary = path().join("/usr/bin", "fallow");
    const globalBin = path().join("/usr/local/bin", "fallow");
    mockRealpaths = {
      [dirSymlinkEntry]: "/outside/bin",
      [dirSymlinkBinary]: "/outside/bin/fallow",
      [fileSymlinkBinary]: "/workspace/untrusted/evil-fallow",
    };
    mockExistsSync = (p) =>
      p === dirSymlinkBinary || p === fileSymlinkBinary || p === globalBin;
    const original = process.env["PATH"];
    process.env["PATH"] =
      `${dirSymlinkEntry}${path().delimiter}/usr/bin${path().delimiter}/usr/local/bin`;
    try {
      expect(findBinaryInPath("fallow")).toBe(globalBin);
    } finally {
      process.env["PATH"] = original;
    }
  });
});

describe("resolveConfiguredBinaryPath (fallow.lspPath honoring)", () => {
  it("uses an exact file path as given", () => {
    const p = "/opt/fallow/fallow-lsp";
    mockExistsSync = (x) => x === p;
    expect(resolveConfiguredBinaryPath(p, "fallow-lsp")).toBe(p);
  });

  it("retries a missing Windows extension (lspPath without .exe)", () => {
    mockPlatform = "win32";
    const configured = "C:\\fallow\\fallow-lsp";
    const withExe = "C:\\fallow\\fallow-lsp.exe";
    mockExistsSync = (x) => x === withExe;
    expect(resolveConfiguredBinaryPath(configured, "fallow-lsp")).toBe(withExe);
  });

  it("resolves the binary inside a directory lspPath", () => {
    const dir = "/opt/fallow/bin";
    const inDir = path().join(dir, "fallow-lsp");
    mockDirs = new Set([dir]);
    mockExistsSync = (x) => x === inDir;
    expect(resolveConfiguredBinaryPath(dir, "fallow-lsp")).toBe(inDir);
  });

  it("resolves the CLI sibling of a configured fallow-lsp path", () => {
    const configured = "/opt/fallow/fallow-lsp";
    const sibling = "/opt/fallow/fallow";
    mockExistsSync = (x) => x === sibling;
    expect(resolveConfiguredBinaryPath(configured, "fallow")).toBe(sibling);
  });

  it("returns null when nothing exists at any interpretation", () => {
    mockExistsSync = () => false;
    expect(resolveConfiguredBinaryPath("/nope/fallow-lsp", "fallow-lsp")).toBeNull();
  });

  it("re-resolves a configured .cmd launcher shim to the sibling native exe on Windows", () => {
    // The reporter's "no matter how I write the path" case: lspPath points
    // straight at the non-spawnable .cmd in an npm prefix bin dir. It must be
    // re-resolved to the native exe under the adjacent node_modules, not honored
    // verbatim (which would still fail to spawn).
    mockPlatform = "win32";
    mockArch = "x64";
    const configured = "C:\\npm-prefix\\fallow-lsp.cmd";
    const native = path().join(
      "C:\\npm-prefix",
      "node_modules",
      "@fallow-cli",
      "win32-x64-msvc",
      "fallow-lsp.exe",
    );
    mockExistsSync = (x) => x === configured || x === native;
    expect(resolveConfiguredBinaryPath(configured, "fallow-lsp")).toBe(native);
  });

  it("falls back to the bare sibling exe when a configured .cmd shim has no platform package", () => {
    mockPlatform = "win32";
    mockArch = "x64";
    const configured = "C:\\tools\\fallow-lsp.cmd";
    const sibling = path().join("C:\\tools", "fallow-lsp.exe");
    mockExistsSync = (x) => x === configured || x === sibling;
    expect(resolveConfiguredBinaryPath(configured, "fallow-lsp")).toBe(sibling);
  });
});
