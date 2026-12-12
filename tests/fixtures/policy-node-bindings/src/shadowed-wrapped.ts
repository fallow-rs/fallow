import { exec as run } from "node:child_process";
import { Worker as W } from "node:worker_threads";

type Run = (cmd: string) => void;

// A comment or a type assertion before the root does not hide the parameter.
export function viaComment(run: Run, cmd: string): void {
  (/* local */ run)(cmd);
}

export function viaAssertion(run: unknown, cmd: string): void {
  (<Run>run)(cmd);
}

export function viaNew(W: new (path: string) => unknown): unknown {
  return new W("./local.js");
}

export function real(cmd: string): unknown {
  run(cmd);
  return new W("./worker.js");
}
