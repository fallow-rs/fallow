import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

export const child = fileURLToPath(new URL("./child.mjs", import.meta.url));

export const run = (...ids: string[]): void => {
  execFileSync(process.execPath, [child, ...ids]);
};
