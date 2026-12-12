import { helper as run } from "./helper";

// The module-wide require() facts cannot tell the binding in `viaRequire`
// from the parameter in `viaParameter`. Neither call takes the require().
export function viaRequire(cmd: string): void {
  const { exec: run } = require("node:child_process");
  run(cmd);
}

export function viaParameter(run: (cmd: string) => void, cmd: string): void {
  run(cmd);
}

export const imported = run;
