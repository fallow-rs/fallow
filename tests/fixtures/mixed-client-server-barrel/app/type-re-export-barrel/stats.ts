// A type-only re-export of `node:fs` loads no code, so this module is not
// server-only.
export type { Stats } from "node:fs";

export const statsVersion = 1;
