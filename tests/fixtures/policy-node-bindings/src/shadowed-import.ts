import * as cp from "node:child_process";
import { exec as run } from "node:child_process";

// A parameter with the name of an import hides the import.
export function viaParameter(run: (cmd: string) => void, cmd: string): void {
  run(cmd);
}

export function viaNamespaceParameter(cp: { exec(cmd: string): void }, cmd: string): void {
  cp.exec(cmd);
}

export function viaCatch(cmd: string): void {
  try {
    void cmd;
  } catch (run) {
    (run as (cmd: string) => void)(cmd);
  }
}

export function viaInnerConst(cmd: string): void {
  const run = (value: string): string => value;
  run(cmd);
}

export function real(cmd: string): void {
  run(cmd);
  cp.exec(cmd);
}
