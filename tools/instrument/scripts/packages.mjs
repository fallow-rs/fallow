// The npm packages of one release, in publish order: the root pins the
// platform packages, so it comes last.

import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const PACKAGE_ROOT = fileURLToPath(new URL("..", import.meta.url));

export const ROOT_PACKAGE = "@fallow-cli/instrument";

export const PLATFORM_PACKAGES = Object.freeze([
  "@fallow-cli/instrument-darwin-arm64",
  "@fallow-cli/instrument-darwin-x64",
  "@fallow-cli/instrument-linux-arm64-gnu",
  "@fallow-cli/instrument-linux-arm64-musl",
  "@fallow-cli/instrument-linux-x64-gnu",
  "@fallow-cli/instrument-linux-x64-musl",
  "@fallow-cli/instrument-win32-arm64-msvc",
  "@fallow-cli/instrument-win32-x64-msvc",
]);

export const PACKAGES = Object.freeze([...PLATFORM_PACKAGES, ROOT_PACKAGE]);

/** The file in the tarball directory that lists the tarballs in publish order. */
export const TARBALL_MANIFEST = "manifest.json";

/**
 * The command and the first arguments that start npm. On Windows npm is a batch
 * file, which only a shell starts, and a shell splits a path with a space. The
 * Node.js folder on Windows holds the npm script, so Node.js runs it directly.
 */
export const npmCommand = (platform = process.platform, execPath = process.execPath) =>
  platform === "win32"
    ? [execPath, [join(dirname(execPath), "node_modules", "npm", "bin", "npm-cli.js")]]
    : ["npm", []];

export const readJson = (path) => JSON.parse(readFileSync(path, "utf8"));
