import type { Mode } from "../src/modes";
import { type Level } from "../src/levels";
export type { Shape } from "../src/shapes";

const mode: Mode = "node";
const level: Level = 1;

export const shared = { environment: mode, retry: level };
