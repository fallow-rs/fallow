const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const {
  SENTINEL_FILENAME,
  packageIdToFilename,
  resolveSentinelPath,
  _isWritable,
} = require("./sentinel-path");

function mkTmp() {
  return fs.mkdtempSync(path.join(os.tmpdir(), "fallow-sentinel-path-"));
}

function cleanup(dir) {
  fs.rmSync(dir, { recursive: true, force: true });
}

test("packageIdToFilename normalises scoped package names", () => {
  assert.equal(packageIdToFilename("@fallow-cli/darwin-arm64"), "fallow-cli__darwin-arm64.json");
  assert.equal(packageIdToFilename("@fallow-cli/linux-x64-gnu"), "fallow-cli__linux-x64-gnu.json");
  assert.equal(packageIdToFilename("fallow"), "fallow.json");
  assert.equal(packageIdToFilename(""), "unknown.json");
  assert.equal(packageIdToFilename(undefined), "unknown.json");
});

test("packageIdToFilename strips backslashes too (Windows scoped paths)", () => {
  assert.equal(packageIdToFilename("@scope\\name"), "scope__name.json");
});

test("isWritable returns true for a writable tmpdir", () => {
  const dir = mkTmp();
  try {
    assert.equal(_isWritable(dir), true);
  } finally {
    cleanup(dir);
  }
});

test("isWritable returns false for a non-existent path", () => {
  assert.equal(_isWritable("/this/path/does/not/exist/probably"), false);
  assert.equal(_isWritable(""), false);
  assert.equal(_isWritable(undefined), false);
});

test("isWritable returns false when the target is a file, not a dir", () => {
  const dir = mkTmp();
  try {
    const filePath = path.join(dir, "a-file");
    fs.writeFileSync(filePath, "x");
    assert.equal(_isWritable(filePath), false);
  } finally {
    cleanup(dir);
  }
});

test("isWritable does not close the probe descriptor twice when unlinkSync fails", (t) => {
  const dir = mkTmp();
  try {
    const closeSpy = t.mock.method(fs, "closeSync");
    t.mock.method(fs, "unlinkSync", () => {
      throw Object.assign(new Error("EPERM"), { code: "EPERM" });
    });

    assert.equal(_isWritable(dir), false);
    assert.equal(closeSpy.mock.callCount(), 1);
  } finally {
    cleanup(dir);
  }
});

test("isWritable removes the probe file without double-closing when closeSync fails", (t) => {
  const dir = mkTmp();
  try {
    const realCloseSync = fs.closeSync.bind(fs);
    const closeSpy = t.mock.method(fs, "closeSync", (fd) => {
      realCloseSync(fd);
      throw Object.assign(new Error("EIO"), { code: "EIO" });
    });

    assert.equal(_isWritable(dir), false);
    assert.equal(closeSpy.mock.callCount(), 1);
    assert.deepEqual(fs.readdirSync(dir), []);
  } finally {
    cleanup(dir);
  }
});

test("resolveSentinelPath never selects platformPkgDir even when writable", () => {
  const platformPkgDir = mkTmp();
  const cacheDir = mkTmp();
  try {
    const result = resolveSentinelPath({
      platformPkgDir,
      packageName: "@fallow-cli/darwin-arm64",
      env: { FALLOW_VERIFY_CACHE_DIR: cacheDir },
    });
    assert.equal(result.location, "cache-dir-env");
    assert.equal(result.writable, true);
    assert.equal(
      result.path,
      path.join(cacheDir, packageIdToFilename("@fallow-cli/darwin-arm64", platformPkgDir)),
    );
    assert.notEqual(result.path, path.join(platformPkgDir, SENTINEL_FILENAME));
  } finally {
    cleanup(platformPkgDir);
    cleanup(cacheDir);
  }
});

test("resolveSentinelPath uses FALLOW_VERIFY_CACHE_DIR as tier 1", () => {
  const cacheDir = mkTmp();
  const missingDir = path.join(cacheDir, "missing-platform-package");
  try {
    const result = resolveSentinelPath({
      platformPkgDir: missingDir,
      packageName: "@fallow-cli/darwin-arm64",
      env: { FALLOW_VERIFY_CACHE_DIR: cacheDir },
    });
    assert.equal(result.location, "cache-dir-env");
    assert.equal(result.writable, true);
    assert.equal(
      result.path,
      path.join(cacheDir, packageIdToFilename("@fallow-cli/darwin-arm64", missingDir)),
    );
  } finally {
    cleanup(cacheDir);
  }
});

test("resolveSentinelPath gives distinct projects distinct sentinel filenames", () => {
  const cacheDir = mkTmp();
  try {
    const a = resolveSentinelPath({
      platformPkgDir: "/proj-a/node_modules/@fallow-cli/darwin-arm64",
      packageName: "@fallow-cli/darwin-arm64",
      env: { FALLOW_VERIFY_CACHE_DIR: cacheDir },
    });
    const b = resolveSentinelPath({
      platformPkgDir: "/proj-b/node_modules/@fallow-cli/darwin-arm64",
      packageName: "@fallow-cli/darwin-arm64",
      env: { FALLOW_VERIFY_CACHE_DIR: cacheDir },
    });
    assert.notEqual(a.path, b.path);
  } finally {
    cleanup(cacheDir);
  }
});

test("resolveSentinelPath uses FALLOW_VERIFY_CACHE_DIR when platform pkg dir is unset", () => {
  const cacheDir = mkTmp();
  try {
    const result = resolveSentinelPath({
      platformPkgDir: undefined,
      packageName: "@fallow-cli/linux-x64-gnu",
      env: { FALLOW_VERIFY_CACHE_DIR: cacheDir },
    });
    assert.equal(result.location, "cache-dir-env");
    assert.equal(result.path, path.join(cacheDir, "fallow-cli__linux-x64-gnu.json"));
  } finally {
    cleanup(cacheDir);
  }
});

test("resolveSentinelPath falls back to XDG_CACHE_HOME on Linux/macOS", () => {
  const homeDir = mkTmp();
  const xdg = path.join(homeDir, "xdg-cache");
  fs.mkdirSync(xdg);
  try {
    const result = resolveSentinelPath({
      platformPkgDir: undefined,
      packageName: "@fallow-cli/darwin-arm64",
      env: { XDG_CACHE_HOME: xdg },
      homedir: homeDir,
      platform: "darwin",
    });
    assert.equal(result.location, "xdg");
    assert.equal(result.writable, true);
    assert.equal(
      result.path,
      path.join(xdg, "fallow", "sentinels", "fallow-cli__darwin-arm64.json"),
    );
    // The fallow/sentinels/ subdir must have been created.
    assert.equal(fs.existsSync(path.join(xdg, "fallow", "sentinels")), true);
  } finally {
    cleanup(homeDir);
  }
});

test("resolveSentinelPath falls back to ~/.cache on Linux/macOS when XDG_CACHE_HOME is unset", () => {
  const homeDir = mkTmp();
  try {
    const result = resolveSentinelPath({
      platformPkgDir: undefined,
      packageName: "@fallow-cli/linux-x64-gnu",
      env: {},
      homedir: homeDir,
      platform: "linux",
    });
    assert.equal(result.location, "home-cache");
    assert.equal(
      result.path,
      path.join(homeDir, ".cache", "fallow", "sentinels", "fallow-cli__linux-x64-gnu.json"),
    );
  } finally {
    cleanup(homeDir);
  }
});

test("resolveSentinelPath uses LOCALAPPDATA on Windows", () => {
  const localAppData = mkTmp();
  try {
    const result = resolveSentinelPath({
      platformPkgDir: undefined,
      packageName: "@fallow-cli/win32-x64-msvc",
      env: { LOCALAPPDATA: localAppData },
      homedir: "/c/Users/test",
      platform: "win32",
    });
    assert.equal(result.location, "localappdata");
    assert.equal(result.writable, true);
    assert.equal(
      result.path,
      path.join(localAppData, "fallow", "sentinels", "fallow-cli__win32-x64-msvc.json"),
    );
  } finally {
    cleanup(localAppData);
  }
});

test("resolveSentinelPath returns no path when every location is non-writable", () => {
  const result = resolveSentinelPath({
    platformPkgDir: undefined,
    packageName: "@fallow-cli/darwin-arm64",
    env: {},
    homedir: undefined,
    platform: "darwin",
  });
  assert.equal(result.path, null);
  assert.equal(result.location, "none");
  assert.equal(result.writable, false);
});

test("resolveSentinelPath returns no path on Windows without LOCALAPPDATA", () => {
  const result = resolveSentinelPath({
    platformPkgDir: undefined,
    packageName: "@fallow-cli/win32-x64-msvc",
    env: {},
    homedir: undefined,
    platform: "win32",
  });
  assert.equal(result.path, null);
  assert.equal(result.location, "none");
});

test("resolveSentinelPath honors injected isWritable + ensureDir for full test isolation", () => {
  const calls = [];
  const result = resolveSentinelPath({
    platformPkgDir: "/synthetic/pkg-dir",
    packageName: "@fallow-cli/darwin-arm64",
    env: { FALLOW_VERIFY_CACHE_DIR: "/synthetic/cache-dir" },
    platform: "darwin",
    isWritable: (dir) => {
      calls.push(["isWritable", dir]);
      return dir === "/synthetic/cache-dir";
    },
    ensureDir: (dir) => {
      calls.push(["ensureDir", dir]);
      return true;
    },
  });
  assert.equal(result.location, "cache-dir-env");
  assert.deepEqual(calls, [
    ["ensureDir", "/synthetic/cache-dir"],
    ["isWritable", "/synthetic/cache-dir"],
  ]);
});

test("resolveSentinelPath rejects relative FALLOW_VERIFY_CACHE_DIR and XDG_CACHE_HOME", () => {
  const homeDir = mkTmp();
  try {
    const result = resolveSentinelPath({
      packageName: "@fallow-cli/darwin-arm64",
      env: { FALLOW_VERIFY_CACHE_DIR: "relative/cache", XDG_CACHE_HOME: "./relative-xdg" },
      homedir: homeDir,
      platform: "darwin",
    });
    assert.equal(result.location, "home-cache");
    assert.equal(
      result.path,
      path.join(homeDir, ".cache", "fallow", "sentinels", "fallow-cli__darwin-arm64.json"),
    );

    const winRelative = resolveSentinelPath({
      packageName: "@fallow-cli/win32-x64-msvc",
      env: { FALLOW_VERIFY_CACHE_DIR: "relative\\cache", LOCALAPPDATA: ".\\local" },
      homedir: undefined,
      platform: "win32",
    });
    assert.equal(winRelative.location, "none");
  } finally {
    cleanup(homeDir);
  }
});

test(
  "resolveSentinelPath rejects symlinked sentinel directories and files",
  { skip: process.platform === "win32" },
  () => {
    const work = mkTmp();
    const realDir = path.join(work, "real");
    const linkDir = path.join(work, "link-dir");
    const homeDir = path.join(work, "home");
    fs.mkdirSync(realDir, { recursive: true });
    fs.mkdirSync(homeDir, { recursive: true });
    fs.symlinkSync(realDir, linkDir, "dir");
    try {
      const dirResult = resolveSentinelPath({
        packageName: "@fallow-cli/darwin-arm64",
        env: { FALLOW_VERIFY_CACHE_DIR: linkDir },
        homedir: homeDir,
        platform: "darwin",
      });
      assert.equal(dirResult.location, "home-cache");

      const trailingSlashDirResult = resolveSentinelPath({
        packageName: "@fallow-cli/darwin-arm64",
        env: { FALLOW_VERIFY_CACHE_DIR: `${linkDir}/` },
        homedir: homeDir,
        platform: "darwin",
      });
      assert.equal(trailingSlashDirResult.location, "home-cache");

      const targetFile = path.join(work, "target.json");
      fs.writeFileSync(targetFile, "{}");
      fs.symlinkSync(targetFile, path.join(realDir, "fallow-cli__darwin-arm64.json"));
      const fileResult = resolveSentinelPath({
        packageName: "@fallow-cli/darwin-arm64",
        env: { FALLOW_VERIFY_CACHE_DIR: realDir },
        homedir: homeDir,
        platform: "darwin",
      });
      assert.equal(fileResult.location, "home-cache");
    } finally {
      cleanup(work);
    }
  },
);

test(
  "resolveSentinelPath creates sentinel directories with 0700 permissions on POSIX",
  { skip: process.platform === "win32" },
  () => {
    const homeDir = mkTmp();
    try {
      const result = resolveSentinelPath({
        packageName: "@fallow-cli/darwin-arm64",
        env: {},
        homedir: homeDir,
        platform: "darwin",
      });
      assert.equal(result.location, "home-cache");
      const mode = fs.lstatSync(path.dirname(result.path)).mode & 0o777;
      assert.equal(mode, 0o700);
    } finally {
      cleanup(homeDir);
    }
  },
);

test("resolveSentinelPath skips cache-dir-env when ensureDir fails for it", () => {
  // FALLOW_VERIFY_CACHE_DIR points at a non-creatable path, XDG points at a
  // creatable one. Confirm the resolver moves past the env override.
  //
  // A directory nested under a regular FILE is the portable way to make mkdir
  // fail: `/dev/null/inside/a/file` only refuses on POSIX, and on Windows the
  // recursive mkdir succeeds against the current drive, which both defeats the
  // assertion and creates C:\dev outside any temp directory.
  const homeDir = mkTmp();
  const blocker = path.join(homeDir, "not-a-directory");
  fs.writeFileSync(blocker, "");
  try {
    const result = resolveSentinelPath({
      platformPkgDir: undefined,
      packageName: "@fallow-cli/darwin-arm64",
      env: { FALLOW_VERIFY_CACHE_DIR: path.join(blocker, "inside", "a", "file") },
      homedir: homeDir,
      platform: "darwin",
    });
    assert.equal(result.location, "home-cache");
  } finally {
    cleanup(homeDir);
  }
});
