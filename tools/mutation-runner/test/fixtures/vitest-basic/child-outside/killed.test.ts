import { type ChildProcess, spawn } from "node:child_process";
import { once } from "node:events";

import { afterAll, beforeAll, expect, test } from "vitest";

import { child } from "./run.ts";

let server: ChildProcess;

beforeAll(async () => {
  server = spawn(process.execPath, [child, "rkilled", "wait"]);
  await once(server.stdout!, "data");
});

test("a", () => expect(true).toBe(true));

afterAll(async () => {
  server.kill();
  await once(server, "exit");
});
