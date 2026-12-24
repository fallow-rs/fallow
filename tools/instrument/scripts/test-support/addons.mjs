// Packs a release with text files in place of the addons, for the tests of
// the release scripts.

import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { PLATFORM_PACKAGES } from "../packages.mjs";

export const VERSION = "0.1.0-rc.3";

export const addonName = (name) => `${name.split("/")[1].replace("-", ".")}.node`;

export const writeAddons = (path, names = PLATFORM_PACKAGES) => {
  mkdirSync(path);
  for (const name of names) writeFileSync(join(path, addonName(name)), `addon of ${name}`);
  return path;
};
