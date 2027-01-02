#!/usr/bin/env node

import { installWindowsChildProcessPolicy } from "./src/windows-child-process.mjs";

installWindowsChildProcessPolicy();

// A reader that closes the pipe early does not need the rest of the output.
process.stdout.on("error", (error) => {
  // Windows can report the closed pipe as `EOF`.
  if (error?.code === "EPIPE" || error?.code === "EOF") process.exit(0);
  throw error;
});

try {
  const { assertNodeRuntime, assertTypescriptBackendResolvable } =
    await import("./src/backend-preflight.mjs");
  assertNodeRuntime();
  assertTypescriptBackendResolvable();
  const { run } = await import("./src/cli.mjs");
  await run({ input: process.stdin, output: process.stdout, args: process.argv.slice(2) });
} catch (error) {
  const message = error instanceof Error ? error.message : String(error);
  process.stderr.write(`fallow-type-aware: ${message}\n`);
  process.stdin.destroy();
  process.exitCode = 2;
}
