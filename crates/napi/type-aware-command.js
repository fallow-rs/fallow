const fs = require("node:fs");
const path = require("node:path");

// The first `node.exe` on a Windows PATH that is not Bun. Under Bun,
// `process.execPath` is `bun.exe`, and Bun puts its `node` in a `bun-node-*`
// folder, but the type-aware companion needs Node.js (fallow-rs/fallow#6343).
// A relative folder and a folder in `node_modules` are skipped, so a project
// cannot supply the interpreter.
const windowsNodeOnPath = (pathValue, realpath = fs.realpathSync) => {
  for (const rawDir of (pathValue ?? "").split(path.win32.delimiter)) {
    const dir = rawDir.trim().replace(/^"(.*)"$/, "$1");
    if (!path.win32.isAbsolute(dir) || dir.toLowerCase().split(/[\\/]/u).includes("node_modules")) {
      continue;
    }
    if (path.win32.basename(dir).toLowerCase().startsWith("bun-node-")) continue;
    const candidate = path.win32.join(dir, "node.exe");
    let target;
    try {
      target = realpath(candidate);
    } catch {
      continue;
    }
    if (path.win32.basename(target).toLowerCase() === "bun.exe") continue;
    return candidate;
  }
  return undefined;
};

const typeAwareCommand = (
  companion,
  {
    platform = process.platform,
    execPath = process.execPath,
    bunVersion = process.versions.bun,
    pathValue = process.env.PATH,
    realpath = fs.realpathSync,
  } = {},
) => {
  if (platform !== "win32") return { binary: companion, script: null };
  const node = bunVersion === undefined ? undefined : windowsNodeOnPath(pathValue, realpath);
  return { binary: node ?? execPath, script: companion };
};

const configureTypeAwareCommand = (companion) => {
  const command = typeAwareCommand(companion);
  process.env.FALLOW_TYPE_AWARE_BIN = command.binary;
  // Marks the wiring as wrapper-provided node_modules resolution so
  // `type-aware status` does not report it as a user-set override.
  process.env.FALLOW_TYPE_AWARE_BIN_SOURCE = "npm-wrapper";
  if (command.script) {
    process.env.FALLOW_TYPE_AWARE_SCRIPT = command.script;
  }
};

module.exports = { configureTypeAwareCommand, typeAwareCommand };
